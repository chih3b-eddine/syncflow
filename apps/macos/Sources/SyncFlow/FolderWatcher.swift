import CoreServices
import Foundation

/// Tells when something below a folder changes.
final class FolderWatcher {
    private var stream: FSEventStreamRef?
    private let changed: () -> Void

    init?(path: String, changed: @escaping () -> Void) {
        self.changed = changed
        var context = FSEventStreamContext()
        context.info = Unmanaged.passUnretained(self).toOpaque()
        let callback: FSEventStreamCallback = { _, info, count, paths, _, _ in
            guard let info else { return }
            let watcher = Unmanaged<FolderWatcher>.fromOpaque(info).takeUnretainedValue()
            let paths = paths.assumingMemoryBound(to: UnsafePointer<CChar>.self)
            // SyncFlow's own records change at every look; they are not news.
            let news = (0..<count).contains {
                !String(cString: paths[$0]).contains("/.syncflow")
            }
            if news { watcher.changed() }
        }
        // Changes within two seconds arrive together.
        stream = FSEventStreamCreate(nil, callback, &context, [path] as CFArray,
                                     FSEventStreamEventId(kFSEventStreamEventIdSinceNow), 2,
                                     FSEventStreamCreateFlags(kFSEventStreamCreateFlagFileEvents))
        guard let stream else { return nil }
        FSEventStreamSetDispatchQueue(stream, .main)
        FSEventStreamStart(stream)
    }

    deinit {
        guard let stream else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        FSEventStreamRelease(stream)
    }
}
