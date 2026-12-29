import AVFoundation
import AppKit
import ImageIO
import PDFKit
import SwiftUI
import SyncFlowEngine

/// A picture, a song player, PDF pages, or a placeholder for anything else.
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
            case .music: SongPreview(url: url)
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

private struct ImagePreview: View {
    let url: URL
    @State var picture: CGImage?
    @State var failed = false

    var body: some View {
        Group {
            if let picture {
                Image(decorative: picture, scale: 1)
                    .resizable()
                    .scaledToFit()
                    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .accessibilityLabel(url.lastPathComponent)
            } else if failed {
                NoPreview(url: url)
            } else {
                InfinitySpinner(width: 56)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: 380)
        .task {
            let source = url
            picture = await Task.detached { thumbnail(source) }.value
            failed = picture == nil
        }
    }
}

private struct SongPreview: View {
    let url: URL
    @State var player: AVAudioPlayer?
    @State var failed = false
    @State var playing = false
    @State var position = 0.0
    private let clock = Timer.publish(every: 0.25, on: .main, in: .common).autoconnect()

    init(url: URL) { self.url = url }

    var body: some View {
        Group {
            if failed {
                NoPreview(url: url)
            } else {
                controls
            }
        }
        .onAppear {
            player = try? AVAudioPlayer(contentsOf: url)
            failed = player == nil
        }
        .onDisappear { player?.stop() }
        .onReceive(clock) { _ in
            guard let player else { return }
            position = player.currentTime
            playing = player.isPlaying
        }
    }

    private var controls: some View {
        VStack(spacing: 12) {
            Image(systemName: "music.note")
                .font(.system(size: 52))
                .foregroundColor(.white)
                .frame(width: 140, height: 140)
                .background(Brand.button,
                            in: RoundedRectangle(cornerRadius: 30, style: .continuous))
            Slider(value: Binding(get: { position }, set: { seek($0) }),
                   in: 0...max(player?.duration ?? 0, 0.1))
            HStack {
                Note(clockText(position))
                Spacer()
                Note(clockText(player?.duration ?? 0))
            }
            PillButton(title: playing ? "Pause" : "Play",
                       symbol: playing ? "pause.fill" : "play.fill") { toggle() }
        }
        .frame(maxWidth: .infinity)
    }

    private func seek(_ time: Double) {
        position = time
        player?.currentTime = time
    }

    private func toggle() {
        guard let player else { return }
        if player.isPlaying { player.pause() } else { player.play() }
        playing = player.isPlaying
    }

    private func clockText(_ seconds: Double) -> String {
        String(format: "%d:%02d", Int(seconds) / 60, Int(seconds) % 60)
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
