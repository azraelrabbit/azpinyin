import Cocoa

/// Pure native macOS non-activating floating candidate panel (AppKit + CoreGraphics + NSVisualEffectView).
/// Zero WebView, zero focus stealing.
final class CandidatePanel: NSPanel {
    private let contentViewBox = CandidateContentView()

    init() {
        super.init(
            contentRect: NSRect(x: 0, y: 0, width: 280, height: 76),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        isFloatingPanel = true
        level = .popUpMenu
        backgroundColor = .clear
        isOpaque = false
        hasShadow = true
        ignoresMouseEvents = false
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]

        let visual = NSVisualEffectView(frame: NSRect(x: 0, y: 0, width: 280, height: 76))
        visual.material = .hudWindow
        visual.state = .active
        visual.blendingMode = .behindWindow
        visual.wantsLayer = true
        visual.layer?.cornerRadius = 10
        visual.layer?.masksToBounds = true
        visual.autoresizingMask = [.width, .height]

        contentViewBox.frame = visual.bounds
        contentViewBox.autoresizingMask = [.width, .height]
        visual.addSubview(contentViewBox)
        self.contentView = visual
    }

    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    func hidePanel() {
        orderOut(nil)
    }

    func updateFromWireLine(_ line: String, anchorRect: NSRect) {
        let trimmed = line.trimmingCharacters(in: .newlines)
        let parts = trimmed.split(separator: "\t", omittingEmptySubsequences: false)
        guard parts.count >= 10, parts[0] == "POPUP" else {
            hidePanel()
            return
        }
        let visible = parts[1] == "1"
        if !visible {
            hidePanel()
            return
        }
        let preedit = wireUnesc(String(parts[2]))
        let badge = "\(wireUnesc(String(parts[3]))) · \(wireUnesc(String(parts[4])))"
        let highlighted = Int(parts[5]) ?? 0

        var items: [(String, String, String)] = []
        for rawItem in parts.dropFirst(10) {
            let f = rawItem.split(separator: "|", maxSplits: 2, omittingEmptySubsequences: false)
            if f.count == 3 {
                items.append((wireUnesc(String(f[0])), wireUnesc(String(f[1])), wireUnesc(String(f[2]))))
            }
        }

        let size = contentViewBox.update(preedit: preedit, badge: badge, items: items, highlighted: highlighted)
        var origin = NSPoint(x: anchorRect.origin.x, y: anchorRect.origin.y - size.height - 6)
        if let screen = NSScreen.screens.first(where: { $0.frame.contains(anchorRect.origin) }) ?? NSScreen.main {
            let vf = screen.visibleFrame
            if origin.x + size.width > vf.maxX {
                origin.x = max(vf.minX, vf.maxX - size.width)
            }
            if origin.y < vf.minY {
                origin.y = min(vf.maxY - size.height, anchorRect.maxY + 6)
            }
        }
        setFrame(NSRect(origin: origin, size: size), display: true)
        orderFrontRegardless()
    }
}

private final class CandidateContentView: NSView {
    private var preedit: String = ""
    private var badge: String = ""
    private var items: [(String, String, String)] = []
    private var highlighted: Int = 0

    private let preFont = NSFont.systemFont(ofSize: 13.5, weight: .semibold)
    private let candFont = NSFont.systemFont(ofSize: 16.0, weight: .regular)
    private let commentFont = NSFont.systemFont(ofSize: 11.5, weight: .regular)
    private let badgeFont = NSFont.systemFont(ofSize: 11.5, weight: .semibold)

    override var isFlipped: Bool { true }

    func update(preedit: String, badge: String, items: [(String, String, String)], highlighted: Int) -> NSSize {
        self.preedit = preedit
        self.badge = badge
        self.items = items
        self.highlighted = highlighted

        let preW = (preedit as NSString).size(withAttributes: [.font: preFont]).width
        let badgeW = (badge as NSString).size(withAttributes: [.font: badgeFont]).width + 14
        var candsW: CGFloat = 0
        for (i, item) in items.enumerated() {
            if i > 0 { candsW += 10 }
            let main = "\(item.0). \(item.1)" as NSString
            candsW += main.size(withAttributes: [.font: candFont]).width + 14
            if !item.2.isEmpty {
                candsW += (item.2 as NSString).size(withAttributes: [.font: commentFont]).width + 6
            }
        }
        let width = ceil(max(180, max(preW + 18 + badgeW, candsW)) + 24)
        let height: CGFloat = items.isEmpty ? 42 : 76
        needsDisplay = true
        return NSSize(width: width, height: height)
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)

        // Subtle outer border
        NSColor.separatorColor.setStroke()
        let borderPath = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 10, yRadius: 10)
        borderPath.lineWidth = 1
        borderPath.stroke()

        // Preedit
        (preedit as NSString).draw(
            at: NSPoint(x: 12, y: 9),
            withAttributes: [.font: preFont, .foregroundColor: NSColor.controlAccentColor]
        )

        // Mode badge
        let badgeSize = (badge as NSString).size(withAttributes: [.font: badgeFont])
        let badgeRect = NSRect(x: bounds.width - 12 - badgeSize.width - 12, y: 8, width: badgeSize.width + 12, height: 20)
        NSColor.controlAccentColor.withAlphaComponent(0.16).setFill()
        NSBezierPath(roundedRect: badgeRect, xRadius: 4, yRadius: 4).fill()
        (badge as NSString).draw(
            at: NSPoint(x: badgeRect.minX + 6, y: badgeRect.minY + 2),
            withAttributes: [.font: badgeFont, .foregroundColor: NSColor.controlAccentColor]
        )

        // Candidates (horizontal)
        var x: CGFloat = 12
        let y: CGFloat = 38
        for (idx, item) in items.enumerated() {
            let main = "\(item.0). \(item.1)"
            let mainSz = (main as NSString).size(withAttributes: [.font: candFont])
            let cmtW = item.2.isEmpty ? 0 : (item.2 as NSString).size(withAttributes: [.font: commentFont]).width + 5
            let boxW = mainSz.width + cmtW + 14
            let pill = NSRect(x: x, y: y, width: boxW, height: 28)
            let isHl = idx == highlighted
            if isHl {
                NSColor.controlAccentColor.setFill()
                NSBezierPath(roundedRect: pill, xRadius: 6, yRadius: 6).fill()
            }
            let fg: NSColor = isHl ? .white : .labelColor
            (main as NSString).draw(
                at: NSPoint(x: x + 7, y: y + (28 - mainSz.height) / 2),
                withAttributes: [.font: candFont, .foregroundColor: fg]
            )
            if !item.2.isEmpty {
                let cFg: NSColor = isHl ? NSColor.white.withAlphaComponent(0.85) : .secondaryLabelColor
                (item.2 as NSString).draw(
                    at: NSPoint(x: x + 7 + mainSz.width + 5, y: y + 7),
                    withAttributes: [.font: commentFont, .foregroundColor: cFg]
                )
            }
            x += boxW + 10
        }
    }
}
