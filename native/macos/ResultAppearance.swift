import SwiftUI

struct ResultAppearance: Equatable {
    let highlightsNames: Bool
    let monospacedMetadata: Bool
    let showAppExtensions: Bool
}

final class ResultNameHighlight {
    private let handle: OpaquePointer?
    private let apps: Bool

    init(query: String, apps: Bool) {
        self.apps = apps
        handle = query.utf8.contains(0) || query.isEmpty ? nil : query.withCString(drill_highlight_prepare)
    }

    deinit { drill_highlight_free(handle) }

    private final class Spans {
        var ranges: [Range<Int>] = []

        static let append: DrillHighlightCallback = { context, start, length in
            guard let context else { return }
            Unmanaged<Spans>.fromOpaque(context).takeUnretainedValue().ranges.append(start..<(start + length))
        }
    }

    @MainActor
    func text(for name: String, displayedName: String, font: NSFont,
              alignment: NSTextAlignment, lineBreakMode: NSLineBreakMode) -> NSAttributedString {
        let spans = Spans()
        if let handle {
            name.withCString {
                let emit = Unmanaged.passUnretained(spans).toOpaque()
                let find = apps ? drill_highlight_app_spans : drill_highlight_spans
                find(handle, $0, emit, Spans.append)
            }
        }

        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = alignment
        paragraph.lineBreakMode = lineBreakMode
        let text = NSMutableAttributedString(string: displayedName, attributes: [.font: font, .paragraphStyle: paragraph])
        guard !spans.ranges.isEmpty else { return text }
        let emphasis = NSFontManager.shared.convert(font, toHaveTrait: .boldFontMask)
        let bytes = displayedName.utf8
        let count = bytes.count
        // The bridge describes UTF-8 scalar boundaries. AppKit's ranges count
        // UTF-16 code units, including both halves of a supplementary scalar.
        var previous = bytes.startIndex
        var position = 0
        for span in spans.ranges where span.lowerBound < count {
            let start = bytes.index(bytes.startIndex, offsetBy: span.lowerBound)
            let end = bytes.index(start, offsetBy: min(span.upperBound, count) - span.lowerBound)
            position += String(decoding: bytes[previous..<start], as: UTF8.self).utf16.count
            let length = String(decoding: bytes[start..<end], as: UTF8.self).utf16.count
            text.addAttribute(.font, value: emphasis, range: NSRange(location: position, length: length))
            previous = end
            position += length
        }
        return text
    }
}

struct ResultPresentation {
    let appearance: ResultAppearance
    let highlight: ResultNameHighlight?

    func displaysSameStyle(as other: Self?) -> Bool {
        appearance == other?.appearance && highlight === other?.highlight
    }

    @MainActor
    func displayName(of row: SearchRow, in field: NSTextField, font: NSFont) {
        let displayedName = row.displayName(showingAppExtensions: appearance.showAppExtensions)
        if let highlight {
            field.attributedStringValue = highlight.text(for: row.name, displayedName: displayedName, font: font,
                                                         alignment: field.alignment, lineBreakMode: field.lineBreakMode)
        } else {
            field.stringValue = displayedName
        }
    }
}

struct ResultArtwork: View {
    let row: SearchRow?
    let defaults: UserDefaults
    var size: ResultArtworkSize = .compact

    var body: some View {
        if let row {
            ResultIcon(row: row, size: size).id(row.path).defaultAppStorage(defaults)
        } else {
            Image(systemName: "folder").foregroundStyle(.secondary).accessibilityHidden(true)
        }
    }
}

func resultDisplayName(_ name: String, isDirectory: Bool, showingAppExtensions: Bool) -> String {
    let bytes = name.utf8
    guard isDirectory, !showingAppExtensions, bytes.count > 4,
          bytes.suffix(4).elementsEqual(".app".utf8, by: { byte, expected in
              let lowercased = (0x41...0x5a).contains(byte) ? byte + 0x20 : byte
              return lowercased == expected
          })
    else { return name }
    return String(decoding: bytes.dropLast(4), as: UTF8.self)
}

extension SearchRow {
    func displayName(showingAppExtensions: Bool) -> String {
        resultDisplayName(name, isDirectory: isDirectory, showingAppExtensions: showingAppExtensions)
    }

    func hasSameIcon(as other: Self) -> Bool {
        guard path == other.path, isDirectory == other.isDirectory else { return false }
        if size == other.size && modifiedSeconds == other.modifiedSeconds && modifiedNanos == other.modifiedNanos {
            return true
        }
        return thumbnailVersion == other.thumbnailVersion
    }

    func displaysSameValues(as other: Self) -> Bool {
        hasSameIcon(as: other) && name.utf8.elementsEqual(other.name.utf8)
            && size == other.size && modifiedSeconds == other.modifiedSeconds
    }
}

@MainActor
func resultScroll(document: NSView, horizontally: Bool = false) -> NSScrollView {
    let scroll = NSScrollView()
    scroll.hasVerticalScroller = true
    scroll.hasHorizontalScroller = horizontally
    scroll.autohidesScrollers = true
    scroll.documentView = document
    return scroll
}
