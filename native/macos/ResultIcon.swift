import Darwin
import os
import QuickLookThumbnailing
import SwiftUI
import UniformTypeIdentifiers

enum ResultArtworkSize: Int, Sendable {
    case compact = 32
    case grid = 96

    var points: CGFloat { CGFloat(rawValue) }

    func thumbnailRequest(at url: URL, type: UTType) -> QLThumbnailGenerator.Request {
        let request = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: points, height: points),
                                                   scale: 2, representationTypes: .thumbnail)
        request.contentType = type
        return request
    }
}

struct ThumbnailVersion: Equatable {
    let type: UTType
    let size: UInt64?
    let modifiedSeconds: Int64?
    let modifiedNanos: UInt32
}

extension SearchRow {
    var thumbnailVersion: ThumbnailVersion? {
        guard !isDirectory else { return nil }
        let pathExtension = (name as NSString).pathExtension.lowercased()
        let type: UTType
        if name.lowercased().hasSuffix(".mp4") {
            type = .mpeg4Movie
        } else {
            guard !pathExtension.isEmpty, let imageType = UTType(filenameExtension: pathExtension),
                  imageType.conforms(to: .image) else { return nil }
            type = imageType
        }
        return ThumbnailVersion(type: type, size: size, modifiedSeconds: modifiedSeconds, modifiedNanos: modifiedNanos)
    }
}

enum FileIconAvailability: Sendable {
    case localFile(ResidentFileVersion)
    case localDirectory
    case dataless(inICloud: Bool)
    case unavailable

    var downloadHelp: String? {
        switch self {
        case .dataless(inICloud: true):
            return "This file is stored in iCloud and hasn’t been downloaded."
        case .dataless(inICloud: false):
            return "This file hasn’t been downloaded to this Mac."
        default:
            return nil
        }
    }
}

private struct IconArtwork {
    let image: CGImage?
    let availability: FileIconAvailability
    var animation: AnimatedIcon?
}

private enum IconRequest: Equatable {
    case photosLibrary(ResultArtworkSize)
    case file(FileIconRequest)

    var thumbnailVersion: ThumbnailVersion? {
        guard case let .file(file) = self else { return nil }
        return file.thumbnailVersion
    }
}

private struct FileIconRequest: Equatable {
    let path: Data
    let fileExtension: String
    let isDirectory: Bool
    let embeddedExtension: String?
    let enabled: Bool
    let thumbnailVersion: ThumbnailVersion?
    let artworkSize: ResultArtworkSize
}

private final class IconRead: Operation, @unchecked Sendable {
    private static let gifFrames = GIFFrameCache()
    private let request: IconRequest
    private let inspect: @Sendable (Data) -> FileIconAvailability
    private let decodeGIF: @Sendable (Data) -> AnimatedIcon?
    private let deliver: @MainActor (IconArtwork) -> Void

    init(request: IconRequest, inspect: @escaping @Sendable (Data) -> FileIconAvailability,
         decodeGIF: @escaping @Sendable (Data) -> AnimatedIcon?,
         deliver: @escaping @MainActor (IconArtwork) -> Void) {
        self.request = request
        self.inspect = inspect
        self.decodeGIF = decodeGIF
        self.deliver = deliver
    }

    override func main() {
        guard !isCancelled else { return }
        let artwork = autoreleasepool {
            switch request {
            case let .photosLibrary(size):
                let type = UTType("com.apple.photos.library") ?? .package
                let image = resultIconBitmap(NSWorkspace.shared.icon(for: type), size: size)
                return IconArtwork(image: image, availability: .unavailable)
            case let .file(file):
                return fileArtwork(for: file)
            }
        }
        guard !isCancelled else { return }
        Task { @MainActor in
            if !self.isCancelled { self.deliver(artwork) }
        }
    }

    private func fileArtwork(for request: FileIconRequest) -> IconArtwork {
        let policy = IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES
        let scope = IOPOL_SCOPE_THREAD
        let previous = getiopolicy_np(policy, scope)
        let canInspect = previous >= 0 && setiopolicy_np(policy, scope, IOPOL_MATERIALIZE_DATALESS_FILES_OFF) == 0
        defer { if canInspect { _ = setiopolicy_np(policy, scope, previous) } }

        let availability = canInspect ? inspect(request.path) : .unavailable
        if !isCancelled, request.thumbnailVersion?.type == .gif, case let .localFile(version) = availability {
            let key = GIFFrameCache.Key(path: request.path, version: version)
            if let animation = Self.gifFrames.animation(for: key) {
                return IconArtwork(image: nil, availability: availability, animation: animation)
            }
            let decoded = decodeGIF(request.path)
            let current = inspect(request.path)
            guard case let .localFile(after) = current, after == version else {
                return IconArtwork(image: typeIcon(for: request), availability: current)
            }
            if let animation = decoded {
                Self.gifFrames.insert(animation, for: key)
                return IconArtwork(image: nil, availability: current, animation: animation)
            }
            return IconArtwork(image: typeIcon(for: request), availability: current)
        }
        return IconArtwork(image: image(for: request, availability: availability), availability: availability)
    }

    private func image(for request: FileIconRequest, availability: FileIconAvailability) -> CGImage? {
        guard !isCancelled else { return nil }
        if case .dataless = availability { return typeIcon(for: request) }
        if let preview = request.thumbnailVersion {
            if preview.type != .gif, case .localFile = availability, let path = String(data: request.path, encoding: .utf8),
               let thumbnail = thumbnail(at: path, type: preview.type, size: request.artworkSize) { return thumbnail }
            return typeIcon(for: request)
        }
        if request.embeddedExtension != nil {
            if case .localFile = availability, !request.isDirectory, request.enabled,
               let decoded = embeddedIcon(at: request.path) { return decoded }
            return typeIcon(for: request)
        }
        switch availability {
        case .localFile, .localDirectory:
            guard let path = String(data: request.path, encoding: .utf8) else { return nil }
            return resultIconBitmap(NSWorkspace.shared.icon(forFile: path), size: request.artworkSize)
        case .dataless, .unavailable:
            return nil
        }
    }

    private func typeIcon(for request: FileIconRequest) -> CGImage? {
        let type: UTType
        if request.isDirectory {
            type = .folder
        } else if let preview = request.thumbnailVersion {
            type = preview.type
        } else {
            type = UTType(filenameExtension: request.fileExtension) ?? (request.embeddedExtension == nil ? .data : .executable)
        }
        return resultIconBitmap(NSWorkspace.shared.icon(for: type), size: request.artworkSize)
    }

    private func embeddedIcon(at path: Data) -> CGImage? {
        var pixels = Data(count: 32 * 32 * 4)
        let decoded = pixels.withUnsafeMutableBytes { output in
            path.withUnsafeBytes { input in
                drill_decode_icon(input.bindMemory(to: UInt8.self).baseAddress, input.count,
                                  output.bindMemory(to: UInt8.self).baseAddress, output.count)
            }
        }
        guard decoded, let provider = CGDataProvider(data: pixels as CFData) else { return nil }
        return CGImage(width: 32, height: 32, bitsPerComponent: 8, bitsPerPixel: 32,
                       bytesPerRow: 128, space: CGColorSpaceCreateDeviceRGB(),
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: true,
                       intent: .defaultIntent)
    }

    private func thumbnail(at path: String, type: UTType, size: ResultArtworkSize) -> CGImage? {
        // Use the system thumbnail provider instead of parsing video in the icon worker.
        let thumbnail = size.thumbnailRequest(at: URL(fileURLWithPath: path), type: type)
        let generator = QLThumbnailGenerator.shared
        let ready = DispatchSemaphore(value: 0)
        let result = OSAllocatedUnfairLock(initialState: nil as CGImage?)
        generator.generateBestRepresentation(for: thumbnail) { representation, _ in
            result.withLock { $0 = representation?.cgImage }
            ready.signal()
        }
        let deadline = DispatchTime.now() + .seconds(3)
        while !isCancelled {
            let nextPoll = min(deadline, .now() + .milliseconds(50))
            if ready.wait(timeout: nextPoll) == .success {
                return result.withLock { $0 }
            }
            if DispatchTime.now() >= deadline { break }
        }
        generator.cancel(thumbnail)
        return nil
    }
}

let inspectFileIconAvailability: @Sendable (Data) -> FileIconAvailability = { path in
    var name = path
    name.append(0)
    var info = stat()
    let status = name.withUnsafeBytes { bytes in
        lstat(bytes.bindMemory(to: CChar.self).baseAddress!, &info)
    }
    let kind = info.st_mode & S_IFMT
    guard status == 0, kind == S_IFREG || kind == S_IFDIR else { return .unavailable }
    guard info.st_flags & UInt32(SF_DATALESS) != 0 else { return kind == S_IFDIR ? .localDirectory : .localFile(ResidentFileVersion(info)) }
    guard kind == S_IFREG else { return .unavailable }
    guard let path = String(data: path, encoding: .utf8) else { return .dataless(inICloud: false) }
    let url = URL(fileURLWithPath: path)
    let inICloud = (try? url.resourceValues(forKeys: [.isUbiquitousItemKey]))?.isUbiquitousItem == true
    return .dataless(inICloud: inICloud)
}

func resultIconBitmap(_ image: NSImage, size: ResultArtworkSize = .compact) -> CGImage? {
    let side = size.rawValue * 2
    guard let bitmap = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8,
                                 bytesPerRow: side * 4, space: CGColorSpaceCreateDeviceRGB(),
                                 bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { return nil }
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: bitmap, flipped: false)
    image.draw(in: CGRect(x: 0, y: 0, width: side, height: side), from: .zero,
               operation: .copy, fraction: 1)
    NSGraphicsContext.restoreGraphicsState()
    return bitmap.makeImage()
}

struct ResultIcon: View {
    let row: SearchRow
    var size: ResultArtworkSize = .compact
    var inspect: @Sendable (Data) -> FileIconAvailability = inspectFileIconAvailability
    var reduceMotionOverride: Bool?
    var decodeGIF: @Sendable (Data) -> AnimatedIcon? = { AnimatedIcon.decodeGIF($0) }
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @AppStorage("showExeIcons") private var showExeIcons = true
    @AppStorage("showAppImageIcons") private var showAppImageIcons = true
    @State private var result: (request: IconRequest, artwork: IconArtwork)?
    @State private var read: Operation?
    private static let queue = makeQueue("Drill result icons")
    private static let thumbnailQueue = makeQueue("Drill file thumbnails")
    private static let gifQueue = makeQueue("Drill GIF previews")

    private static func makeQueue(_ name: String) -> OperationQueue {
        let queue = OperationQueue()
        queue.name = name
        queue.qualityOfService = .utility
        queue.maxConcurrentOperationCount = 1
        return queue
    }

    private var request: IconRequest {
        let name = row.name.lowercased()
        if row.isDirectory, name.hasSuffix(".photoslibrary"), name != ".photoslibrary" {
            return .photosLibrary(size)
        }
        let embedded = name.hasSuffix(".exe") ? "exe" : name.hasSuffix(".appimage") ? "appimage" : nil
        return .file(FileIconRequest(
            path: row.path, fileExtension: embedded ?? (name as NSString).pathExtension,
            isDirectory: row.isDirectory, embeddedExtension: embedded,
            enabled: embedded == "exe" ? showExeIcons : embedded == "appimage" && showAppImageIcons,
            thumbnailVersion: embedded == nil ? row.thumbnailVersion : nil,
            artworkSize: size
        ))
    }

    var body: some View {
        let request = self.request
        let artwork = result?.request == request ? result?.artwork : nil
        let icon = Group {
            if let animation = artwork?.animation {
                AnimatedResultIcon(animation: animation, reduceMotion: reduceMotionOverride ?? reduceMotion).id(animation.id)
            } else if let image = artwork?.image {
                Image(decorative: image, scale: 2).resizable().scaledToFit()
            } else {
                Image(systemName: row.isDirectory ? "folder" : "doc")
                    .font(size == .grid ? .system(size: 64) : nil)
                    .foregroundStyle(.secondary)
            }
        }
        .frame(width: size.points, height: size.points)
        .accessibilityHidden(true)
        Group {
            if let help = artwork?.availability.downloadHelp {
                icon.overlay(alignment: .bottomTrailing) {
                    Image(systemName: "icloud.and.arrow.down")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.primary)
                        .padding(3)
                        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 4))
                        .opacity(0.85)
                        .allowsHitTesting(false)
                }
                .background { IconHoverTip(message: help) }
            } else {
                icon
            }
        }
        .task(id: request) {
            read?.cancel()
            result = nil
            // Only visible rows retry. Recycled rows cancel their queued or in-flight request.
            let hasThumbnail = request.thumbnailVersion != nil
            let queue = request.thumbnailVersion?.type == .gif ? Self.gifQueue
                : hasThumbnail ? Self.thumbnailQueue : Self.queue
            let limit = hasThumbnail ? 16 : 64
            while !Task.isCancelled && queue.operationCount >= limit {
                do { try await Task.sleep(nanoseconds: 100_000_000) } catch { return }
            }
            guard !Task.isCancelled else { return }
            let operation = IconRead(request: request, inspect: inspect, decodeGIF: decodeGIF) { result = (request, $0) }
            read = operation
            queue.addOperation(operation)
        }
        .onDisappear {
            read?.cancel()
            read = nil
            result = nil
        }
    }
}
