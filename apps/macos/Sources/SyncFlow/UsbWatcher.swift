import Foundation
import IOKit
import IOKit.usb

/// Tells when something is plugged into a USB port or pulled out.
final class UsbWatcher {
    private let port: IONotificationPortRef
    private var iterators: [io_iterator_t] = []
    private let changed: () -> Void

    init(changed: @escaping () -> Void) {
        self.changed = changed
        port = IONotificationPortCreate(kIOMainPortDefault)
        IONotificationPortSetDispatchQueue(port, .main)
        let callback: IOServiceMatchingCallback = { info, iterator in
            UsbWatcher.drain(iterator)
            guard let info else { return }
            Unmanaged<UsbWatcher>.fromOpaque(info).takeUnretainedValue().changed()
        }
        for kind in [kIOFirstMatchNotification, kIOTerminatedNotification] {
            var iterator: io_iterator_t = 0
            let added = IOServiceAddMatchingNotification(
                port, kind, IOServiceMatching(kIOUSBHostDeviceClassName), callback,
                Unmanaged.passUnretained(self).toOpaque(), &iterator)
            guard added == KERN_SUCCESS else { continue }
            // Nothing more is told until what is there already has been read.
            UsbWatcher.drain(iterator)
            iterators.append(iterator)
        }
    }

    private static func drain(_ iterator: io_iterator_t) {
        while case let service = IOIteratorNext(iterator), service != 0 {
            IOObjectRelease(service)
        }
    }

    deinit {
        iterators.forEach { IOObjectRelease($0) }
        IONotificationPortDestroy(port)
    }
}
