import AVFoundation
import AppKit
import ImageIO
import PDFKit
import SwiftUI
import SyncFlowEngine

/// A picture, a song or video player, PDF pages, or a placeholder for anything else.
struct FilePreview: View {
    let url: URL

    var body: some View {
        if FileManager.default.fileExists(atPath: url.path) {
            content
            Note(details)
        } else {
            Note("This file is no longer there.")
        }
    }

    private var details: String {
        let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
        let size = UInt64(values?.fileSize ?? 0)
        let changed = values?.contentModificationDate?.timeIntervalSince1970 ?? 0
        return "\(formatBytes(size)) · modified \(day(changed))"
    }

    @ViewBuilder
    private var content: some View {
        if url.pathExtension.lowercased() == "pdf" {
            PDFPages(url: url)
                .frame(height: 360)
                .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        } else {
            switch kindOf(path: url.path) {
            case .music: MediaPreview(url: url, video: false)
            case .videos: MediaPreview(url: url, video: true)
            case .photos: ImagePreview(url: url)
            default: NoPreview(url: url)
            }
        }
    }
}

private struct NoPreview: View {
    let url: URL

    var body: some View {
        let name = url.pathExtension.uppercased()
        VStack(spacing: 12) {
            VStack(spacing: 10) {
                Image(systemName: "doc.fill").font(.system(size: 54))
                Text(name.isEmpty ? "FILE" : name)
                    .font(.system(size: 20, weight: .bold))
                    .lineLimit(1)
            }
            .foregroundColor(.white)
            .frame(width: 150, height: 180)
            .background(Brand.button, in: RoundedRectangle(cornerRadius: 26, style: .continuous))
            Note("No preview for this file.")
            Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
        }
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity)
    }
}

/// Decodes a picture no larger than about a screen.
private func thumbnail(_ url: URL) -> CGImage? {
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
    let options: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: 1600
    ]
    return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
}

/// The width of a picture for a height of 1, read without decoding it.
private func shape(of url: URL) -> CGFloat? {
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
          let facts = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          let width = facts[kCGImagePropertyPixelWidth] as? CGFloat,
          let height = facts[kCGImagePropertyPixelHeight] as? CGFloat,
          width > 0, height > 0 else { return nil }
    // From 5 on, the camera was held sideways.
    let sideways = (facts[kCGImagePropertyOrientation] as? Int ?? 1) >= 5
    return sideways ? height / width : width / height
}

private struct ImagePreview: View {
    let url: URL
    @State var picture: CGImage?
    @State var failed = false

    var body: some View {
        if !failed, let ratio = shape(of: url) {
            // The space is kept from the start, so the sheet opens at its final size.
            ZStack {
                Color.clear
                if let picture {
                    Image(decorative: picture, scale: 1)
                        .resizable()
                        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .accessibilityLabel(url.lastPathComponent)
                        .transition(.opacity)
                } else {
                    InfinitySpinner(width: 56)
                }
            }
            .aspectRatio(ratio, contentMode: .fit)
            .frame(maxWidth: .infinity, maxHeight: 380)
            .task { await load() }
        } else {
            NoPreview(url: url)
        }
    }

    private func load() async {
        let source = url
        let decoding = Task.detached { thumbnail(source) }
        // Shown while the sheet still slides up, it would appear ahead of the sheet.
        try? await Task.sleep(nanoseconds: 550_000_000)
        let decoded = await decoding.value
        failed = decoded == nil
        withAnimation(.easeOut(duration: 0.2)) { picture = decoded }
    }
}

/// Plays a song or a video.
private struct MediaPreview: View {
    @Environment(\.palette) var palette
    let url: URL
    let video: Bool
    @State var player: AVPlayer?
    @State var failed = false
    @State var playing = false
    @State var position = 0.0
    @State var length = 0.0
    private let clock = Timer.publish(every: 0.25, on: .main, in: .common).autoconnect()

    init(url: URL, video: Bool) {
        self.url = url
        self.video = video
    }

    var body: some View {
        Group {
            if failed {
                NoPreview(url: url)
            } else {
                VStack(spacing: 12) {
                    picture
                    controls
                }
            }
        }
        .frame(maxWidth: .infinity)
        .onAppear { player = AVPlayer(url: url) }
        .onDisappear { player?.pause() }
        .onReceive(clock) { _ in
            guard let player, let item = player.currentItem else { return }
            failed = item.status == .failed
            if item.duration.isNumeric { length = item.duration.seconds }
            position = player.currentTime().seconds
            playing = player.rate != 0
        }
    }

    @ViewBuilder
    private var picture: some View {
        if video {
            VideoPicture(player: player).frame(height: 320)
        } else {
            Image(systemName: "music.note")
                .font(.system(size: 52))
                .foregroundColor(.white)
                .frame(width: 140, height: 140)
                .background(Brand.button,
                            in: RoundedRectangle(cornerRadius: 30, style: .continuous))
        }
    }

    private var controls: some View {
        HStack(alignment: .top, spacing: 10) {
            Button { toggle() } label: {
                Image(systemName: playing ? "pause.fill" : "play.fill")
                    .font(.system(size: 20))
                    .foregroundColor(palette.text)
                    .frame(width: 32, height: 24)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            // Level with the time line.
            .offset(y: -4)
            .help(playing ? "Pause" : "Play")
            .accessibilityLabel(playing ? "Pause" : "Play")
            VStack(spacing: 4) {
                Slider(value: Binding(get: { min(position, length) }, set: { seek($0) }),
                       in: 0...max(length, 0.1))
                HStack {
                    Note(clockText(position))
                    Spacer()
                    Note(clockText(length))
                }
            }
        }
    }

    private func seek(_ time: Double) {
        position = time
        player?.seek(to: CMTime(seconds: time, preferredTimescale: 600),
                     toleranceBefore: .zero, toleranceAfter: .zero)
    }

    private func toggle() {
        guard let player else { return }
        if player.rate != 0 {
            player.pause()
        } else {
            // At the end, start again.
            if length > 0 && position >= length - 0.1 { seek(0) }
            player.play()
        }
        playing = player.rate != 0
    }

    private func clockText(_ seconds: Double) -> String {
        String(format: "%d:%02d", Int(seconds) / 60, Int(seconds) % 60)
    }
}

/// The moving picture of a video, without the system's own controls.
private struct VideoPicture: NSViewRepresentable {
    let player: AVPlayer?

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        view.layer = AVPlayerLayer()
        view.wantsLayer = true
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {
        (view.layer as? AVPlayerLayer)?.player = player
    }
}

/// Every page, scrolled like in Preview.
private struct PDFPages: NSViewRepresentable {
    let url: URL

    func makeNSView(context: Context) -> PDFView {
        let view = PDFView()
        view.autoScales = true
        view.displayMode = .singlePageContinuous
        view.document = PDFDocument(url: url)
        return view
    }

    func updateNSView(_ view: PDFView, context: Context) {}
}
