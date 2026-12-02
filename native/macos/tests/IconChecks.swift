import os
import SwiftUI
import UniformTypeIdentifiers

private struct IconFailure: Error { let message: String }

// AppKit chooses which cached cells to reuse. Supply the original name cell on
// the next request to exercise its same-path update deterministically.
@MainActor
private final class ReusingIconTable: NativeResultsTable {
    var nameCell: NSView?

    override func makeView(withIdentifier identifier: NSUserInterfaceItemIdentifier, owner: Any?) -> NSView? {
        nameCell ?? super.makeView(withIdentifier: identifier, owner: owner)
    }
}

@MainActor
func exerciseResultIcons() throws {
    try exerciseIconHoverTip()
    let domain = "DrillIconTest-\(UUID())"
    let preferences = UserDefaults(suiteName: domain)!
    defer { preferences.removePersistentDomain(forName: domain) }

    func mount(_ content: some View, side: CGFloat = 32) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: side, height: side),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = NSHostingView(rootView: content.defaultAppStorage(preferences))
        return window
    }

    func snapshot(_ window: NSWindow, view target: NSView? = nil, side: CGFloat = 32) throws -> Data {
        guard let view = target ?? window.contentView,
              view.fittingSize == NSSize(width: side, height: side) else {
            throw IconFailure(message: "Result artwork must occupy \(side) × \(side) points")
        }
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
            throw IconFailure(message: "Could not allocate an icon snapshot")
        }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        guard let png = bitmap.representation(using: .png, properties: [:]) else {
            throw IconFailure(message: "Could not read the rendered icon")
        }
        return png
    }

    func nativeReference(_ image: NSImage, size: ResultArtworkSize = .compact, side: CGFloat = 32) throws -> Data {
        guard let raster = resultIconBitmap(image, size: size),
              raster.width == Int(side * 2), raster.height == Int(side * 2) else {
            throw IconFailure(message: "Could not render the native reference artwork")
        }
        let reference = mount(Image(decorative: raster, scale: 2).resizable().frame(width: side, height: side), side: side)
        return try snapshot(reference, side: side)
    }

    func rowWindow(_ path: String, directory: Bool = false, reduceMotion: Bool = false,
                   size: ResultArtworkSize = .compact, side: CGFloat = 32,
                   inspect: @escaping @Sendable (Data) -> FileIconAvailability = inspectFileIconAvailability,
                   decodeGIF: @escaping @Sendable (Data) -> AnimatedIcon? = { AnimatedIcon.decodeGIF($0) }) -> NSWindow {
        let url = URL(fileURLWithPath: path, isDirectory: directory)
        let row = SearchRow(url: url, path: Data(url.path.utf8), name: url.lastPathComponent, rank: 0,
                            isDirectory: directory, size: nil, modifiedSeconds: nil, modifiedNanos: 0)
        return mount(ResultIcon(row: row, size: size, inspect: inspect,
                                reduceMotionOverride: reduceMotion, decodeGIF: decodeGIF), side: side)
    }

    @discardableResult
    func wait(_ window: NSWindow, _ message: String, view: NSView? = nil, side: CGFloat = 32,
              until matches: (Data) -> Bool) throws -> Data {
        let deadline = Date(timeIntervalSinceNow: 5)
        repeat {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.025))
            let rendered = try snapshot(window, view: view, side: side)
            if matches(rendered) { return rendered }
        } while Date() < deadline
        throw IconFailure(message: message)
    }

    // Coalesce the old query's removal and the next query's first result into
    // one table update, preserving the file's exact path while its kind changes.
    let model = SearchModel()
    let table = ReusingIconTable(frame: .zero)
    let surface = ResultsTable(model: model, input: ResultInput(model: model) { _ in },
                               defaults: preferences, list: true, table: table)
    let layout = ResultPresentation(appearance: ResultAppearance(highlightsNames: false,
                                                                 monospacedMetadata: true,
                                                                 showAppExtensions: false), highlight: nil)
    let tableWindow = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 240, height: 48),
                               styleMask: .borderless, backing: .buffered, defer: false)
    tableWindow.contentView = surface.scroll
    let manager = FileManager.default
    let item = manager.temporaryDirectory.appendingPathComponent("DrillIcon-\(UUID()).exe")
    try Data().write(to: item)
    defer { try? manager.removeItem(at: item) }
    func samePathRow(directory: Bool) -> SearchRow {
        SearchRow(url: item, path: Data(item.path.utf8), name: item.lastPathComponent, rank: 0,
                  isDirectory: directory, size: 0, modifiedSeconds: nil, modifiedNanos: 0)
    }

    model.append([samePathRow(directory: false)])
    surface.update(layout)
    guard let cell = table.view(atColumn: 0, row: 0, makeIfNecessary: true) as? NSTableCellView,
          let icon = cell.subviews.first(where: { !($0 is NSTextField) }) else {
        throw IconFailure(message: "Missing hosted icon in the result name cell")
    }
    table.nameCell = cell
    let executableType = UTType(filenameExtension: "exe") ?? .executable
    let executableArt = try nativeReference(NSWorkspace.shared.icon(for: executableType))
    try wait(tableWindow, "Expected native executable artwork in the original cell", view: icon) { $0 == executableArt }
    try manager.removeItem(at: item)
    try manager.createDirectory(at: item, withIntermediateDirectories: false)
    model.query = " "
    model.append([samePathRow(directory: true)])
    surface.update(layout)
    guard table.view(atColumn: 0, row: 0, makeIfNecessary: true) === cell else {
        throw IconFailure(message: "Expected to reuse the existing result name cell")
    }
    let folderArt = try nativeReference(NSWorkspace.shared.icon(for: .folder))
    try wait(tableWindow, "Reused same-path cell retained file artwork after becoming a folder", view: icon) {
        $0 == folderArt
    }

    // Use the installed system app and a repository file. Compare the displayed pixels with
    // this machine's Icon Services artwork, which can differ across macOS versions and themes.
    let document = URL(fileURLWithPath: "Cargo.toml").path
    for (path, directory) in [("/System/Applications/Calculator.app", true), (document, false)] {
        let expected = try nativeReference(NSWorkspace.shared.icon(forFile: path))
        try wait(rowWindow(path, directory: directory), "Missing native artwork for \(path)") { $0 == expected }
    }
    let gridDocumentArt = try nativeReference(NSWorkspace.shared.icon(forFile: document), size: .grid, side: 96)
    try wait(rowWindow(document, size: .grid, side: 96), "Grid should render full-size native artwork", side: 96) {
        $0 == gridDocumentArt
    }

    // The nonexistent mixed-case library should show a type icon without inspecting its path.
    let library = manager.temporaryDirectory.appendingPathComponent("DrillIcon-\(UUID()).PhOtOsLiBrArY")
    let libraryInspections = OSAllocatedUnfairLock(initialState: 0)
    let libraryWindow = rowWindow(library.path, directory: true, inspect: { _ in
        libraryInspections.withLock { $0 += 1 }
        return .dataless(inICloud: true)
    })
    let photosArt = try nativeReference(NSWorkspace.shared.icon(for: UTType("com.apple.photos.library") ?? .package))
    try wait(libraryWindow, "Expected native Photos library type artwork") { $0 == photosArt }
    try require(libraryInspections.withLock { $0 } == 0, "A Photos library icon must never inspect its path")

    // A three-second, 2:1 H.264 fixture with orange and cyan halves.
    let mp4 = URL(fileURLWithPath: "native/macos/tests/fixtures/drill-thumbnail.MP4")
    let gridThumbnail = ResultArtworkSize.grid.thumbnailRequest(at: mp4, type: .mpeg4Movie)
    let compactThumbnail = ResultArtworkSize.compact.thumbnailRequest(at: mp4, type: .mpeg4Movie)
    try require(gridThumbnail.size == CGSize(width: 96, height: 96) && gridThumbnail.scale == 2
                && compactThumbnail.size == CGSize(width: 32, height: 32) && compactThumbnail.scale == 2,
                "Quick Look requests must match the artwork size in points at the same backing scale")
    func showsWidescreenColors(_ png: Data) -> Bool {
        guard let bitmap = NSBitmapImageRep(data: png) else { return false }
        let x = bitmap.pixelsWide / 4
        let y = bitmap.pixelsHigh / 2
        guard let left = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB),
              let right = bitmap.colorAt(x: 3 * x, y: y)?.usingColorSpace(.deviceRGB),
              let top = bitmap.colorAt(x: x, y: 1)?.usingColorSpace(.deviceRGB) else { return false }
        return left.redComponent - left.blueComponent > 0.35
            && right.blueComponent - right.redComponent > 0.2
            && right.greenComponent - right.redComponent > 0.2
            && top.alphaComponent < 0.1
    }
    try wait(rowWindow(mp4.path), "An MP4 should show its video frame without stretching it",
             until: showsWidescreenColors)
    try wait(rowWindow(mp4.path, size: .grid, side: 96),
             "Grid should render larger aspect-fit video thumbnails", side: 96, until: showsWidescreenColors)
    let gif = URL(fileURLWithPath: "tools/exe-icon-wasm/tests/fixtures/drill-animated.GIF")
    let reopenedGIF = manager.temporaryDirectory.appendingPathComponent("drill-gif-cache-\(UUID()).gif")
    try manager.copyItem(at: gif, to: reopenedGIF)
    defer { try? manager.removeItem(at: reopenedGIF) }
    let decodeCount = OSAllocatedUnfairLock(initialState: 0)
    let decode: @Sendable (Data) -> AnimatedIcon? = { path in
        decodeCount.withLock { $0 += 1 }
        return AnimatedIcon.decodeGIF(path)
    }
    let gifWindow = rowWindow(reopenedGIF.path, decodeGIF: decode)
    func gifCenter(_ png: Data) -> NSColor? {
        guard let image = NSBitmapImageRep(data: png) else { return nil }
        return image.colorAt(x: image.pixelsWide / 2, y: image.pixelsHigh / 2)?.usingColorSpace(.deviceRGB)
    }
    func redFrame(_ png: Data) -> Bool {
        guard let color = gifCenter(png) else { return false }
        return color.redComponent - color.blueComponent > 0.4
    }
    try wait(gifWindow, "The GIF should present its first frame", until: redFrame)
    try wait(gifWindow, "The GIF should advance to the cyan frame") {
        guard let color = gifCenter($0) else { return false }
        return color.blueComponent - color.redComponent > 0.25 && color.greenComponent > 0.6
    }
    try wait(gifWindow, "The GIF should loop back to its first frame", until: redFrame)
    gifWindow.contentView = nil
    let stillGIF = rowWindow(reopenedGIF.path, reduceMotion: true, decodeGIF: decode)
    try wait(stillGIF, "Reduce Motion should show the first GIF frame", until: redFrame)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
    let stillFrame = try snapshot(stillGIF)
    try require(redFrame(stillFrame), "Reduce Motion should keep the GIF still")
    try require(decodeCount.withLock { $0 } == 1, "Remounting a GIF should reuse the decoded frames")
    let gridGIF = rowWindow(reopenedGIF.path, reduceMotion: true, size: .grid, side: 96, decodeGIF: decode)
    try wait(gridGIF, "Grid should reuse bounded GIF frames at the preview size", side: 96, until: redFrame)
    try require(decodeCount.withLock { $0 } == 1, "Displaying a larger GIF should reuse the same decoded frames")
    do {
        let file = try FileHandle(forWritingTo: reopenedGIF)
        defer { try? file.close() }
        try file.seekToEnd()
        try file.write(contentsOf: Data([0]))
    }
    let changedGIF = rowWindow(reopenedGIF.path, reduceMotion: true, decodeGIF: decode)
    try wait(changedGIF, "A same-path edit should refresh the GIF preview", until: redFrame)
    try require(decodeCount.withLock { $0 } == 2, "Changed files should miss the frame cache")
    if let animation = AnimatedIcon.decodeGIF(Data(gif.path.utf8)) {
        let frameBytes = animation.frames.reduce(0) { $0 + $1.image.bytesPerRow * $1.image.height }
        let cache = GIFFrameCache(byteLimit: (frameBytes + 256 * animation.frames.count) * 2, entryLimit: 3)
        let sample = ResidentFileVersion(stat())
        let keys = (0..<3).map { GIFFrameCache.Key(path: Data([UInt8($0)]), version: sample) }
        cache.insert(animation, for: keys[0])
        cache.insert(animation, for: keys[1])
        _ = cache.animation(for: keys[0])
        cache.insert(animation, for: keys[2])
        try require(cache.animation(for: keys[0]) != nil && cache.animation(for: keys[1]) == nil
                    && cache.animation(for: keys[2]) != nil, "A full cache should evict the least recently used GIF")
    } else {
        throw IconFailure(message: "Could not decode the GIF cache fixture")
    }



    let movies = manager.temporaryDirectory.appendingPathComponent("DrillMovies-\(UUID())", isDirectory: true)
    try manager.createDirectory(at: movies, withIntermediateDirectories: false)
    defer { try? manager.removeItem(at: movies) }
    guard let canvas = CGContext(data: nil, width: 96, height: 48, bitsPerComponent: 8, bytesPerRow: 0,
                                 space: CGColorSpaceCreateDeviceRGB(),
                                 bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else {
        throw IconFailure(message: "Could not allocate the image thumbnail fixture")
    }
    canvas.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
    canvas.fill(CGRect(x: 0, y: 0, width: 48, height: 48))
    canvas.setFillColor(red: 0, green: 1, blue: 1, alpha: 1)
    canvas.fill(CGRect(x: 48, y: 0, width: 48, height: 48))
    guard let image = canvas.makeImage() else { throw IconFailure(message: "Could not draw the image fixture") }
    let colors = NSBitmapImageRep(cgImage: image)
    for (ext, format) in [("PNG", NSBitmapImageRep.FileType.png), ("jpg", .jpeg)] {
        guard let data = colors.representation(using: format, properties: [:]) else {
            throw IconFailure(message: "Could not encode the image thumbnail fixture")
        }
        try data.write(to: movies.appendingPathComponent("thumbnail-example.\(ext)"))
    }
    let imageModel = SearchModel(root: movies)
    imageModel.query = "thumbnail-example"
    let driver = WindowDriver(window: tableWindow)
    try driver.wait("Did not find the image thumbnail fixtures") { imageModel.phase == .finished }
    try require(imageModel.rows.count == 2, "The search should find both image thumbnail fixtures")
    for row in imageModel.rows {
        try wait(mount(ResultIcon(row: row)), "The \(row.name) result should show its content without stretching it",
                 until: showsWidescreenColors)
    }
    let invalidPNG = movies.appendingPathComponent("invalid.png")
    try Data("invalid image".utf8).write(to: invalidPNG)
    let pngArt = try nativeReference(NSWorkspace.shared.icon(for: .png))
    try wait(rowWindow(invalidPNG.path), "An invalid PNG should show the PNG file type icon") { $0 == pngArt }

    let invalid = movies.appendingPathComponent("invalid.mp4")
    try Data("invalid movie".utf8).write(to: invalid)
    let link = movies.appendingPathComponent("link.mp4")
    try manager.createSymbolicLink(at: link, withDestinationURL: mp4)
    let movieArt = try nativeReference(NSWorkspace.shared.icon(for: .mpeg4Movie))
    let iCloud = FileIconAvailability.dataless(inICloud: true)
    try require(iCloud.downloadHelp == "This file is stored in iCloud and hasn’t been downloaded.",
                "An iCloud placeholder should explain the cloud badge")
    let offline = FileIconAvailability.dataless(inICloud: false)
    try require(FileIconAvailability.localFile(ResidentFileVersion(stat())).downloadHelp == nil
                && offline.downloadHelp == "This file hasn’t been downloaded to this Mac.",
                "Offline tooltips should name iCloud only when macOS identifies the provider")
    let placeholderArt = try snapshot(mount(Image(systemName: "doc").foregroundStyle(.secondary)
        .frame(width: 32, height: 32)))
    try wait(rowWindow(mp4.path, inspect: { _ in iCloud }), "iCloud files should show a badge over their file icon") {
        $0 != movieArt && $0 != placeholderArt
    }
    let gifArt = try nativeReference(NSWorkspace.shared.icon(for: .gif))
    let staticGIF = movies.appendingPathComponent("single-frame.gif")
    // A 1 × 1 red GIF with one image block.
    guard let staticBytes = Data(base64Encoded: "R0lGODlhAQABAIAAAP8AAAAAACwAAAAAAQABAAACAkQBADs=") else {
        throw IconFailure(message: "Could not construct the single-frame GIF fixture")
    }
    try staticBytes.write(to: staticGIF)
    try wait(rowWindow(staticGIF.path), "A single-frame GIF should render its sandboxed frame", until: redFrame)
    let rejectedGIF = movies.appendingPathComponent("rejected.gif")
    try manager.copyItem(at: gif, to: rejectedGIF)
    try wait(rowWindow(rejectedGIF.path, decodeGIF: { _ in nil }),
             "A rejected GIF should retain the file-type icon") { $0 == gifArt }
    let cloudGIF = rowWindow(reopenedGIF.path, inspect: { _ in iCloud }, decodeGIF: decode)
    try wait(cloudGIF, "An offloaded GIF must show its cloud badge even if frames are cached") {
        $0 != gifArt && $0 != placeholderArt && !redFrame($0)
    }
    try require(decodeCount.withLock { $0 } == 2, "An offloaded GIF must not decode")
    let offloadedDuringRead = movies.appendingPathComponent("offloaded-during-read.gif")
    try manager.copyItem(at: gif, to: offloadedDuringRead)
    let offloaded = OSAllocatedUnfairLock(initialState: false)
    let stale = rowWindow(offloadedDuringRead.path, inspect: { path in
        offloaded.withLock { $0 } ? iCloud : inspectFileIconAvailability(path)
    }, decodeGIF: { _ in
        offloaded.withLock { $0 = true }
        return nil
    })
    try wait(stale, "A failed decode must recheck residency before falling back") {
        $0 != gifArt && $0 != placeholderArt && !redFrame($0)
    }
    let pdf = movies.appendingPathComponent("offline.pdf")
    let pdfArt = try nativeReference(NSWorkspace.shared.icon(for: .pdf))
    try wait(rowWindow(pdf.path, inspect: { _ in offline }), "A dataless PDF should also show a badge") {
        $0 != pdfArt && $0 != placeholderArt
    }
    let png = movies.appendingPathComponent("thumbnail-example.PNG")
    try wait(rowWindow(png.path, inspect: { _ in iCloud }), "A dataless PNG should show only its badged type icon") {
        $0 != pngArt && $0 != placeholderArt && !showsWidescreenColors($0)
    }
    let imageFolder = movies.appendingPathComponent("folder.png", isDirectory: true)
    try manager.createDirectory(at: imageFolder, withIntermediateDirectories: false)
    let imageFolderArt = try nativeReference(NSWorkspace.shared.icon(forFile: imageFolder.path))
    try wait(rowWindow(imageFolder.path, directory: true), "Folders named .png should show a folder icon") {
        $0 == imageFolderArt
    }
    for file in [invalid, link] {
        try wait(rowWindow(file.path), "Unavailable video frames should show the movie icon") { $0 == movieArt }
    }
    let folder = movies.appendingPathComponent("folder.mp4", isDirectory: true)
    try manager.createDirectory(at: folder, withIntermediateDirectories: false)
    let folderIcon = try nativeReference(NSWorkspace.shared.icon(forFile: folder.path))
    try wait(rowWindow(folder.path, directory: true), "Folders named .mp4 should show the folder icon") {
        $0 == folderIcon
    }

    let fixtures = [("tools/exe-icon-wasm/tests/fixtures/icon-pe32.exe", "exe", "showExeIcons"),
                    ("tools/appimage-icon-wasm/tests/fixtures/linked-png.AppImage", "appimage", "showAppImageIcons")]
    for (path, ext, key) in fixtures {
        let generic = try nativeReference(NSWorkspace.shared.icon(for: UTType(filenameExtension: ext) ?? .executable))
        // Keep the other format disabled throughout to exercise independent preferences.
        preferences.set(false, forKey: ext == "exe" ? "showAppImageIcons" : "showExeIcons")
        preferences.set(false, forKey: key)
        let window = rowWindow(path)
        try wait(window, "Disabled \(ext) preview did not show the generic type icon") { $0 == generic }
        preferences.set(true, forKey: key)
        let embedded = try wait(window, "Enabling \(ext) previews did not update the visible row") {
            $0 != generic && $0 != placeholderArt
        }
        preferences.set(false, forKey: key)
        try wait(window, "Disabling \(ext) previews did not clear the embedded artwork") { $0 == generic }
        preferences.set(true, forKey: key)
        try wait(window, "Re-enabling \(ext) previews did not restore the same artwork") { $0 == embedded }
    }
}
