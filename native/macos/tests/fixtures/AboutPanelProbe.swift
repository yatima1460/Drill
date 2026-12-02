import AppKit

func selectableText(in view: NSView) -> NSTextView? {
    if let text = view as? NSTextView, text.isSelectable { return text }
    return view.subviews.lazy.compactMap(selectableText).first
}

let expectedLines = Array(CommandLine.arguments.dropFirst())
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
app.orderFrontStandardAboutPanel(nil)
guard let text = app.windows.compactMap(\.contentView).compactMap(selectableText).first,
      let layout = text.layoutManager, let container = text.textContainer else {
    fatalError("The standard About panel has no selectable credits")
}
let credits = text.string as NSString
layout.ensureLayout(for: container)
let laidOutGlyphs = layout.glyphRange(forBoundingRect: text.visibleRect, in: container)
for line in expectedLines {
    let characters = credits.range(of: line)
    precondition(characters.location != NSNotFound, "Missing About text: \(line)")
    let glyphs = layout.glyphRange(forCharacterRange: characters, actualCharacterRange: nil)
    var fragment = NSRange()
    _ = layout.lineFragmentUsedRect(forGlyphAt: glyphs.location, effectiveRange: &fragment)
    precondition(NSIntersectionRange(laidOutGlyphs, glyphs) == glyphs, "Clipped About text: \(line)")
    precondition(NSIntersectionRange(fragment, glyphs) == glyphs, "Wrapped About text: \(line)")
}
