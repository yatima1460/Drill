import AppKit
import QuickLookUI

@MainActor
func checkNativeQuickLook(window: NSWindow, expected: URL) throws {
    guard let content = window.contentView, let table = resultsTable(in: content),
          table.numberOfRows > 0 else { throw WindowFailure("No result row to preview") }
    let row = table.rect(ofRow: 0)
    let location = table.convert(NSPoint(x: row.minX + 10, y: row.midY), to: nil)
    guard let event = NSEvent.mouseEvent(
        with: .rightMouseDown, location: location, modifierFlags: [],
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, eventNumber: 1, clickCount: 1, pressure: 1
    ), let menu = table.menu(for: event), menu.items.count > 1,
       menu.items[1].title == "Preview" else { throw WindowFailure("Missing row preview menu item") }
    defer {
        if QLPreviewPanel.sharedPreviewPanelExists() { QLPreviewPanel.shared()?.close() }
    }
    menu.performActionForItem(at: 1)
    try WindowDriver(window: window).wait("Quick Look did not present the clicked file") {
        QLPreviewPanel.sharedPreviewPanelExists()
            && QLPreviewPanel.shared()?.currentPreviewItem?.previewItemURL?.resolvingSymlinksInPath()
                == expected.resolvingSymlinksInPath()
    }
}
