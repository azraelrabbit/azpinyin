import Cocoa
import QuartzCore

struct PanelTheme {
    var id: String = "fluent_dark"
    var isVertical: Bool = false
    var showPreeditInPopup: Bool = false
    var fontFamily: String = "PingFang SC"
    var fontSize: CGFloat = 16.0
    var preeditFontSize: CGFloat = 13.5
    var cornerRadius: CGFloat = 10.0
    var itemRadius: CGFloat = 6.0
    var paddingX: CGFloat = 12.0
    var paddingY: CGFloat = 9.0
    var itemGap: CGFloat = 10.0
    var background: NSColor = NSColor(calibratedRed: 28 / 255, green: 30 / 255, blue: 36 / 255, alpha: 245 / 255)
    var border: NSColor = NSColor(calibratedRed: 66 / 255, green: 72 / 255, blue: 86 / 255, alpha: 220 / 255)
    var text: NSColor = NSColor(calibratedRed: 236 / 255, green: 240 / 255, blue: 248 / 255, alpha: 1)
    var preeditText: NSColor = NSColor(calibratedRed: 138 / 255, green: 180 / 255, blue: 248 / 255, alpha: 1)
    var commentText: NSColor = NSColor(calibratedRed: 142 / 255, green: 150 / 255, blue: 168 / 255, alpha: 1)
    var highlightBg: NSColor = NSColor(calibratedRed: 52 / 255, green: 114 / 255, blue: 232 / 255, alpha: 1)
    var highlightText: NSColor = .white
    var badgeBg: NSColor = NSColor(calibratedRed: 46 / 255, green: 52 / 255, blue: 64 / 255, alpha: 1)
    var badgeText: NSColor = NSColor(calibratedRed: 174 / 255, green: 203 / 255, blue: 250 / 255, alpha: 1)

    static func parseWireLine(_ line: String) -> PanelTheme? {
        let parts = line.trimmingCharacters(in: .newlines).split(separator: "\t", omittingEmptySubsequences: false)
        guard parts.count >= 20, parts[0] == "THEME" else { return nil }
        var t = PanelTheme()
        t.id = wireUnesc(String(parts[1]))
        t.isVertical = wireUnesc(String(parts[2])).lowercased() == "vertical"
        t.fontFamily = wireUnesc(String(parts[3]))
        if let v = Double(parts[4]) { t.fontSize = CGFloat(max(11.0, min(28.0, v))) }
        if let v = Double(parts[5]) { t.preeditFontSize = CGFloat(max(10.5, min(24.0, v))) }
        if let v = Double(parts[6]) { t.cornerRadius = CGFloat(max(0.0, min(20.0, v))) }
        if let v = Double(parts[7]) { t.itemRadius = CGFloat(max(0.0, min(14.0, v))) }
        if let v = Double(parts[8]) { t.paddingX = CGFloat(max(6.0, min(24.0, v))) }
        if let v = Double(parts[9]) { t.paddingY = CGFloat(max(4.0, min(20.0, v))) }
        if let v = Double(parts[10]) { t.itemGap = CGFloat(max(4.0, min(24.0, v))) }
        if let c = parseHexColor(wireUnesc(String(parts[11]))) { t.background = c }
        if let c = parseHexColor(wireUnesc(String(parts[12]))) { t.border = c }
        if let c = parseHexColor(wireUnesc(String(parts[13]))) { t.text = c }
        if let c = parseHexColor(wireUnesc(String(parts[14]))) { t.preeditText = c }
        if let c = parseHexColor(wireUnesc(String(parts[15]))) { t.commentText = c }
        if let c = parseHexColor(wireUnesc(String(parts[16]))) { t.highlightBg = c }
        if let c = parseHexColor(wireUnesc(String(parts[17]))) { t.highlightText = c }
        if let c = parseHexColor(wireUnesc(String(parts[18]))) { t.badgeBg = c }
        if let c = parseHexColor(wireUnesc(String(parts[19]))) { t.badgeText = c }
        if parts.count >= 21 {
            t.showPreeditInPopup = parts[20] == "1"
        }
        return t
    }
}

private func parseHexColor(_ raw: String) -> NSColor? {
    let hex = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "#", with: "")
    guard hex.count == 6 || hex.count == 8, let val = UInt64(hex, radix: 16) else { return nil }
    if hex.count == 6 {
        let r = CGFloat((val >> 16) & 0xFF) / 255.0
        let g = CGFloat((val >> 8) & 0xFF) / 255.0
        let b = CGFloat(val & 0xFF) / 255.0
        return NSColor(calibratedRed: r, green: g, blue: b, alpha: 1.0)
    } else {
        let r = CGFloat((val >> 24) & 0xFF) / 255.0
        let g = CGFloat((val >> 16) & 0xFF) / 255.0
        let b = CGFloat((val >> 8) & 0xFF) / 255.0
        let a = CGFloat(val & 0xFF) / 255.0
        return NSColor(calibratedRed: r, green: g, blue: b, alpha: a)
    }
}

/// Pure native macOS non-activating floating candidate panel (AppKit + CoreGraphics).
/// Supports full theme parity with Windows Direct2D, horizontal & vertical layouts,
/// zero-focus-steal mouse candidate clicks, pager arrows, multi-monitor clamping, and Mode Toast auto-hide.
final class CandidatePanel: NSPanel {
    private let visualEffect = NSVisualEffectView(frame: NSRect(x: 0, y: 0, width: 280, height: 76))
    private let contentViewBox = CandidateContentView()
    private var toastWorkItem: DispatchWorkItem?
    private var lastAppliedThemeLine: String = ""

    var onSelectCandidate: ((Int, String) -> Void)? {
        didSet { contentViewBox.onSelectCandidate = onSelectCandidate }
    }
    var onPagePrev: (() -> Void)? {
        didSet { contentViewBox.onPagePrev = onPagePrev }
    }
    var onPageNext: (() -> Void)? {
        didSet { contentViewBox.onPageNext = onPageNext }
    }

    init() {
        super.init(
            contentRect: NSRect(x: -10000, y: -10000, width: 280, height: 76),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        isFloatingPanel = true
        isReleasedWhenClosed = false
        animationBehavior = .none
        // Float cleanly above popUpMenu, Spotlight, and full-screen spaces
        level = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.popUpMenuWindow)) + 1)
        backgroundColor = .clear
        isOpaque = false
        hasShadow = true
        ignoresMouseEvents = false
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]

        visualEffect.material = .popover
        visualEffect.state = .active
        visualEffect.blendingMode = .behindWindow
        visualEffect.wantsLayer = true
        visualEffect.layer?.cornerRadius = 10
        visualEffect.layer?.masksToBounds = true
        visualEffect.autoresizingMask = [.width, .height]

        contentViewBox.frame = visualEffect.bounds
        contentViewBox.autoresizingMask = [.width, .height]
        visualEffect.addSubview(contentViewBox)
        self.contentView = visualEffect
    }

    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    /// Pre-warm CoreText PingFang SC glyph cache and offscreen drawing pipeline at app launch
    /// so the very first keystroke never pays the 40–150 ms cold font-loading stall.
    func warmUpRenderer() {
        contentViewBox.warmUpFonts()
    }

    func applyThemeWireLine(_ line: String) {
        if line == lastAppliedThemeLine {
            return
        }
        if let theme = PanelTheme.parseWireLine(line) {
            lastAppliedThemeLine = line
            visualEffect.layer?.cornerRadius = theme.cornerRadius
            if let rgb = theme.background.usingColorSpace(.sRGB) {
                let lum = 0.299 * rgb.redComponent + 0.587 * rgb.greenComponent + 0.114 * rgb.blueComponent
                let targetName: NSAppearance.Name = lum >= 0.5 ? .aqua : .darkAqua
                if visualEffect.appearance?.name != targetName {
                    visualEffect.appearance = NSAppearance(named: targetName)
                }
            }
            contentViewBox.setTheme(theme)
        }
    }

    func hidePanel() {
        toastWorkItem?.cancel()
        toastWorkItem = nil
        orderOut(nil)
    }

    func updateFromWireLine(_ line: String, anchorRect: NSRect) {
        let trimmed = line.trimmingCharacters(in: .newlines)
        let parts = trimmed.split(separator: "\t", omittingEmptySubsequences: false)
        guard parts.count >= 10, parts[0] == "POPUP" else {
            hidePanel()
            return
        }
        updateFromPopupParts(parts.dropFirst(1), anchorRect: anchorRect)
    }

    func updateFromPopupParts(_ fields: ArraySlice<Substring>, anchorRect: NSRect) {
        toastWorkItem?.cancel()
        toastWorkItem = nil

        guard fields.count >= 9 else {
            hidePanel()
            return
        }
        let base = fields.startIndex
        let visible = fields[base] == "1"
        if !visible {
            hidePanel()
            return
        }
        let preedit = wireUnesc(String(fields[base + 1]))
        let badge = "\(wireUnesc(String(fields[base + 2]))) · \(wireUnesc(String(fields[base + 3])))"
        let highlighted = Int(fields[base + 4]) ?? 0
        let hasPrevPage = fields[base + 6] == "1"
        let hasNextPage = fields[base + 7] == "1"

        var items: [(String, String, String)] = []
        for rawItem in fields.dropFirst(9) {
            let f = rawItem.split(separator: "|", maxSplits: 2, omittingEmptySubsequences: false)
            if f.count == 3 {
                items.append((wireUnesc(String(f[0])), wireUnesc(String(f[1])), wireUnesc(String(f[2]))))
            }
        }

        if preedit.isEmpty && items.isEmpty {
            hidePanel()
            return
        }

        let effectiveAnchor: NSRect
        if !anchorRect.origin.x.isFinite || !anchorRect.origin.y.isFinite
            || (anchorRect.origin.x == 0 && anchorRect.origin.y == 0)
            || (anchorRect.origin.x == 0 && anchorRect.size.width == 0 && anchorRect.size.height == 0)
        {
            let pt = NSEvent.mouseLocation
            effectiveAnchor = NSRect(x: pt.x, y: pt.y, width: 2, height: 22)
        } else {
            effectiveAnchor = anchorRect
        }

        let screen = NSScreen.screens.first(where: { $0.frame.contains(effectiveAnchor.origin) })
            ?? NSScreen.screens.first(where: { $0.frame.intersects(effectiveAnchor) })
            ?? NSScreen.main
        let maxPanelWidth: CGFloat = min(1400, max(480, (screen?.visibleFrame.width ?? 1280) - 24))

        let size = contentViewBox.update(
            preedit: preedit,
            badge: badge,
            items: items,
            highlighted: highlighted,
            hasPrevPage: hasPrevPage,
            hasNextPage: hasNextPage,
            maxWidth: maxPanelWidth
        )

        var origin = NSPoint(x: effectiveAnchor.origin.x, y: effectiveAnchor.origin.y - size.height - 6)
        if let vf = screen?.visibleFrame {
            if origin.x + size.width > vf.maxX {
                origin.x = max(vf.minX + 4, vf.maxX - size.width - 4)
            }
            if origin.x < vf.minX {
                origin.x = vf.minX + 4
            }
            if origin.y < vf.minY {
                origin.y = min(vf.maxY - size.height - 4, effectiveAnchor.maxY + 6)
            }
            if origin.y + size.height > vf.maxY {
                origin.y = max(vf.minY + 4, vf.maxY - size.height - 4)
            }
        }

        let wasVisible = isVisible
        let sizeChanged = frame.size != size
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        setFrame(NSRect(origin: origin, size: size), display: false, animate: false)
        contentViewBox.displayIfNeeded()
        CATransaction.commit()
        if !wasVisible {
            orderFrontRegardless()
        } else if sizeChanged {
            DispatchQueue.main.async { [weak self] in
                self?.invalidateShadow()
            }
        }

        // Mode Toast (visible with 0 candidates): auto-hide cleanly after 850ms
        if items.isEmpty {
            let work = DispatchWorkItem { [weak self] in
                self?.orderOut(nil)
            }
            toastWorkItem = work
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.85, execute: work)
        }
    }
}

private final class CandidateContentView: NSView {
    private var theme = PanelTheme()
    private var preedit: String = ""
    private var badge: String = ""
    private var items: [(String, String, String)] = []
    private var highlighted: Int = 0
    private var hasPrevPage: Bool = false
    private var hasNextPage: Bool = false

    private var preFont: NSFont = NSFont.systemFont(ofSize: 13.5, weight: .semibold)
    private var candFont: NSFont = NSFont.systemFont(ofSize: 16.0, weight: .regular)
    private var commentFont: NSFont = NSFont.systemFont(ofSize: 11.5, weight: .regular)
    private var badgeFont: NSFont = NSFont.systemFont(ofSize: 11.5, weight: .semibold)

    private struct MeasuredCandidate {
        let label: String
        let main: String
        let comment: String
        let mainSz: NSSize
        let cmtSz: NSSize
        let itemW: CGFloat
        let itemH: CGFloat
    }

    private var cachedShowHeader: Bool = false
    private var cachedHasPager: Bool = false
    private var cachedPreSz: NSSize = .zero
    private var cachedBadgeSz: NSSize = .zero
    private var cachedBadgeW: CGFloat = 0
    private var cachedHeaderH: CGFloat = 20
    private var cachedPadY: CGFloat = 6.5
    private var cachedMeasuredItems: [MeasuredCandidate] = []

    private var itemHitBoxes: [(NSRect, Int, String)] = []
    private var prevRect: NSRect? = nil
    private var nextRect: NSRect? = nil

    var onSelectCandidate: ((Int, String) -> Void)?
    var onPagePrev: (() -> Void)?
    var onPageNext: (() -> Void)?

    override var isFlipped: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        rebuildFonts()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        rebuildFonts()
    }

    func warmUpFonts() {
        let sample: NSString = "拼音测试 1. 你好世界"
        _ = sample.size(withAttributes: [.font: preFont])
        _ = sample.size(withAttributes: [.font: candFont])
        _ = sample.size(withAttributes: [.font: commentFont])
        _ = sample.size(withAttributes: [.font: badgeFont])
        let img = NSImage(size: NSSize(width: 16, height: 16))
        img.lockFocus()
        sample.draw(at: .zero, withAttributes: [.font: candFont, .foregroundColor: theme.text])
        img.unlockFocus()
    }

    func setTheme(_ newTheme: PanelTheme) {
        theme = newTheme
        rebuildFonts()
        needsDisplay = true
    }

    private func rebuildFonts() {
        let family = theme.fontFamily.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedFamily = (family.isEmpty || family.caseInsensitiveCompare("Microsoft YaHei UI") == .orderedSame)
            ? "PingFang SC"
            : family

        candFont = NSFont(name: resolvedFamily, size: theme.fontSize)
            ?? NSFont(name: "PingFang SC", size: theme.fontSize)
            ?? NSFont.systemFont(ofSize: theme.fontSize, weight: .regular)
        preFont = NSFont(name: resolvedFamily + " Medium", size: theme.preeditFontSize)
            ?? NSFont(name: resolvedFamily, size: theme.preeditFontSize)
            ?? NSFont.systemFont(ofSize: theme.preeditFontSize, weight: .semibold)
        let cmtSize = max(10.5, theme.fontSize * 0.72)
        commentFont = NSFont(name: resolvedFamily, size: cmtSize)
            ?? NSFont.systemFont(ofSize: cmtSize, weight: .regular)
        badgeFont = NSFont.systemFont(ofSize: max(10.5, theme.preeditFontSize * 0.85), weight: .semibold)
    }

    func update(
        preedit: String,
        badge: String,
        items: [(String, String, String)],
        highlighted: Int,
        hasPrevPage: Bool,
        hasNextPage: Bool,
        maxWidth: CGFloat
    ) -> NSSize {
        self.preedit = preedit
        self.badge = badge
        self.items = items
        self.highlighted = highlighted
        self.hasPrevPage = hasPrevPage
        self.hasNextPage = hasNextPage

        let showHeader = theme.showPreeditInPopup || items.isEmpty
        let hasPager = hasPrevPage || hasNextPage
        let preSz = showHeader ? (preedit as NSString).size(withAttributes: [.font: preFont]) : .zero
        let badgeSz = showHeader ? (badge as NSString).size(withAttributes: [.font: badgeFont]) : .zero
        let badgeW = badgeSz.width + 12
        let headerH = max(20, max(preSz.height, badgeSz.height + 4))
        let pagerW: CGFloat = hasPager ? 42 : 0
        let headerRowW: CGFloat = showHeader ? (preSz.width + 16 + pagerW + badgeW) : 0

        var candsW: CGFloat = 0
        var candsH: CGFloat = 0
        var measured: [MeasuredCandidate] = []
        measured.reserveCapacity(items.count)
        if theme.isVertical {
            for (i, item) in items.enumerated() {
                if i > 0 { candsH += 4 }
                let main = "\(item.0). \(item.1)"
                let mainSz = (main as NSString).size(withAttributes: [.font: candFont])
                let cmtSz = item.2.isEmpty ? .zero : (item.2 as NSString).size(withAttributes: [.font: commentFont])
                let rowW = mainSz.width + (item.2.isEmpty ? 0 : cmtSz.width + 5) + 14
                let rowH = max(mainSz.height, cmtSz.height) + 8
                measured.append(MeasuredCandidate(label: item.0, main: main, comment: item.2, mainSz: mainSz, cmtSz: cmtSz, itemW: rowW, itemH: rowH))
                candsW = max(candsW, rowW)
                candsH += rowH
            }
        } else {
            for (i, item) in items.enumerated() {
                if i > 0 { candsW += theme.itemGap }
                let main = "\(item.0). \(item.1)"
                let mainSz = (main as NSString).size(withAttributes: [.font: candFont])
                let cmtSz = item.2.isEmpty ? .zero : (item.2 as NSString).size(withAttributes: [.font: commentFont])
                let itemW = mainSz.width + (item.2.isEmpty ? 0 : cmtSz.width + 5) + 14
                let itemH = max(mainSz.height, cmtSz.height) + 8
                measured.append(MeasuredCandidate(label: item.0, main: main, comment: item.2, mainSz: mainSz, cmtSz: cmtSz, itemW: itemW, itemH: itemH))
                candsW += itemW
                candsH = max(candsH, itemH)
            }
        }

        let inlinePagerW: CGFloat = (!showHeader && hasPager && !theme.isVertical) ? 38 : 0
        let footerPagerH: CGFloat = (!showHeader && hasPager && theme.isVertical) ? 22 : 0
        let padY: CGFloat = showHeader ? theme.paddingY : min(theme.paddingY, 6.5)

        cachedShowHeader = showHeader
        cachedHasPager = hasPager
        cachedPreSz = preSz
        cachedBadgeSz = badgeSz
        cachedBadgeW = badgeW
        cachedHeaderH = headerH
        cachedPadY = padY
        cachedMeasuredItems = measured

        let minContentW: CGFloat = showHeader ? 150 : 88
        let maxContentW = max(240, maxWidth - theme.paddingX * 2)
        let contentW = min(maxContentW, max(minContentW, max(headerRowW, candsW + inlinePagerW)))
        let width = ceil(contentW + theme.paddingX * 2)
        let height: CGFloat
        if showHeader {
            let sepGap: CGFloat = items.isEmpty ? 0 : 8
            height = ceil(padY * 2 + headerH + sepGap + candsH)
        } else {
            height = ceil(padY * 2 + candsH + footerPagerH)
        }
        needsDisplay = true
        return NSSize(width: width, height: height)
    }

    override func mouseDown(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        if let pr = prevRect, pr.contains(pt) {
            onPagePrev?()
            return
        }
        if let nr = nextRect, nr.contains(pt) {
            onPageNext?()
            return
        }
        for (rect, idx, label) in itemHitBoxes {
            if rect.contains(pt) {
                onSelectCandidate?(idx, label)
                return
            }
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)

        // Translucent theme tint layered over native macOS NSVisualEffectView frosted glass
        let cardPath = NSBezierPath(roundedRect: bounds, xRadius: theme.cornerRadius, yRadius: theme.cornerRadius)
        let bgAlpha = min(theme.background.alphaComponent, 0.88)
        theme.background.withAlphaComponent(bgAlpha).setFill()
        cardPath.fill()

        theme.border.setStroke()
        let borderPath = NSBezierPath(
            roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5),
            xRadius: theme.cornerRadius,
            yRadius: theme.cornerRadius
        )
        borderPath.lineWidth = 1
        borderPath.stroke()

        NSGraphicsContext.saveGraphicsState()
        cardPath.addClip()

        let showHeader = cachedShowHeader
        let hasPager = cachedHasPager
        let badgeSz = cachedBadgeSz
        let badgeW = cachedBadgeW
        let headerH = cachedHeaderH
        let padY = cachedPadY

        prevRect = nil
        nextRect = nil

        if showHeader {
            let badgeX = bounds.width - theme.paddingX - badgeW
            let pagerW: CGFloat = hasPager ? 42 : 0

            // Preedit (clipped to avoid overlapping badge)
            let preMaxW = max(40, badgeX - pagerW - theme.paddingX - 10)
            let preRect = NSRect(x: theme.paddingX, y: padY + 1, width: preMaxW, height: headerH)
            let prePara = NSMutableParagraphStyle()
            prePara.lineBreakMode = .byTruncatingMiddle
            (preedit as NSString).draw(
                in: preRect,
                withAttributes: [
                    .font: preFont,
                    .foregroundColor: theme.preeditText,
                    .paragraphStyle: prePara,
                ]
            )

            // Pager arrows ‹ ›
            if hasPager {
                let pRect = NSRect(x: badgeX - 38, y: padY, width: 17, height: headerH)
                let nRect = NSRect(x: badgeX - 20, y: padY, width: 17, height: headerH)
                if hasPrevPage { prevRect = pRect }
                if hasNextPage { nextRect = nRect }
                ("‹" as NSString).draw(
                    at: NSPoint(x: pRect.minX + 4, y: pRect.minY + 1),
                    withAttributes: [
                        .font: badgeFont,
                        .foregroundColor: hasPrevPage ? theme.preeditText : theme.commentText,
                    ]
                )
                ("›" as NSString).draw(
                    at: NSPoint(x: nRect.minX + 4, y: nRect.minY + 1),
                    withAttributes: [
                        .font: badgeFont,
                        .foregroundColor: hasNextPage ? theme.preeditText : theme.commentText,
                    ]
                )
            }

            // Mode badge pill
            let badgeRect = NSRect(x: badgeX, y: padY, width: badgeW, height: headerH - 1)
            theme.badgeBg.setFill()
            NSBezierPath(roundedRect: badgeRect, xRadius: 4, yRadius: 4).fill()
            (badge as NSString).draw(
                at: NSPoint(x: badgeRect.minX + 6, y: badgeRect.minY + (badgeRect.height - badgeSz.height) / 2),
                withAttributes: [.font: badgeFont, .foregroundColor: theme.badgeText]
            )
        }

        // Candidates (horizontal or vertical)
        itemHitBoxes.removeAll(keepingCapacity: true)
        var curX = theme.paddingX
        var curY = showHeader ? (padY + headerH + 8) : padY
        let fullRowW = bounds.width - theme.paddingX * 2
        var maxRowH: CGFloat = 0

        for (idx, item) in cachedMeasuredItems.enumerated() {
            let main = item.main
            let mainSz = item.mainSz
            let cmtSz = item.cmtSz
            let itemW = item.itemW
            let itemH = item.itemH
            maxRowH = max(maxRowH, itemH)
            let boxW = theme.isVertical ? fullRowW : itemW
            let pill = NSRect(x: curX, y: curY, width: boxW, height: itemH)
            itemHitBoxes.append((pill, idx, item.label))

            let isHl = idx == highlighted
            if isHl {
                theme.highlightBg.setFill()
                NSBezierPath(roundedRect: pill, xRadius: theme.itemRadius, yRadius: theme.itemRadius).fill()
            }
            let fg = isHl ? theme.highlightText : theme.text
            (main as NSString).draw(
                at: NSPoint(x: curX + 7, y: curY + (itemH - mainSz.height) / 2),
                withAttributes: [.font: candFont, .foregroundColor: fg]
            )
            if !item.comment.isEmpty {
                let cFg = isHl ? theme.highlightText.withAlphaComponent(0.85) : theme.commentText
                (item.comment as NSString).draw(
                    at: NSPoint(x: curX + 7 + mainSz.width + 5, y: curY + (itemH - cmtSz.height) / 2),
                    withAttributes: [.font: commentFont, .foregroundColor: cFg]
                )
            }

            if theme.isVertical {
                curY += itemH + 4
            } else {
                curX += itemW + theme.itemGap
            }
        }

        if !showHeader && hasPager {
            let pagerY: CGFloat = theme.isVertical ? curY : padY
            let pagerH: CGFloat = theme.isVertical ? 20 : max(20, maxRowH)
            let rightEdge = bounds.width - theme.paddingX
            let pRect = NSRect(x: rightEdge - 34, y: pagerY, width: 17, height: pagerH)
            let nRect = NSRect(x: rightEdge - 17, y: pagerY, width: 17, height: pagerH)
            if hasPrevPage { prevRect = pRect }
            if hasNextPage { nextRect = nRect }
            let arrowSz = ("‹" as NSString).size(withAttributes: [.font: badgeFont])
            let arrowY = pagerY + (pagerH - arrowSz.height) / 2
            ("‹" as NSString).draw(
                at: NSPoint(x: pRect.minX + 4, y: arrowY),
                withAttributes: [
                    .font: badgeFont,
                    .foregroundColor: hasPrevPage ? theme.preeditText : theme.commentText,
                ]
            )
            ("›" as NSString).draw(
                at: NSPoint(x: nRect.minX + 4, y: arrowY),
                withAttributes: [
                    .font: badgeFont,
                    .foregroundColor: hasNextPage ? theme.preeditText : theme.commentText,
                ]
            )
        }

        NSGraphicsContext.restoreGraphicsState()
    }
}
