import Carbon.HIToolbox
import Cocoa
import Darwin
import InputMethodKit

/// Hardened persistent Unix Domain Socket client talking to `azpinyin-daemon` (/tmp/azpinyin-<user>.sock).
/// - Sets SO_NOSIGPIPE + 150ms send/recv timeouts so daemon restarts never crash or stall host apps.
/// - Buffered reads instead of 1-byte syscalls.
/// - Fails open immediately if daemon is offline.
final class UnixIpcClient {
    private var fd: Int32 = -1
    private var readBuf: [UInt8] = []
    private let socketPath: String
    private let ioLock = NSLock()
    private static let reviveLock = NSLock()
    private static var lastReviveTime: TimeInterval = 0
    private static let warmupQueue = DispatchQueue(label: "dev.azpinyin.imkit.warmup", qos: .userInitiated)

    init() {
        self.socketPath = Self.resolveSocketPath()
    }

    private static func resolveSocketPath() -> String {
        var user = ProcessInfo.processInfo.environment["USER"]
        if user == nil || user!.isEmpty {
            user = ProcessInfo.processInfo.environment["LOGNAME"]
        }
        if (user == nil || user!.isEmpty), let pw = getpwuid(getuid()), let cName = pw.pointee.pw_name {
            user = String(cString: cName)
        }
        let raw = user ?? "default"
        let safe = raw.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_" || $0 == "-") }
        return "/tmp/azpinyin-\(safe.isEmpty ? "default" : safe).sock"
    }

    deinit {
        disconnect()
    }

    func disconnect() {
        ioLock.lock()
        disconnectLocked()
        ioLock.unlock()
    }

    private func disconnectLocked() {
        if fd >= 0 {
            close(fd)
            fd = -1
        }
        readBuf.removeAll(keepingCapacity: true)
    }

    private func ensureConnected() -> Bool {
        if fd >= 0 { return true }
        let s = socket(AF_UNIX, SOCK_STREAM, 0)
        guard s >= 0 else { return false }

        // Prevent SIGPIPE from killing the IMKit process if daemon restarts mid-write
        var noSigPipe: Int32 = 1
        _ = setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))

        // Bounded timeouts guarantee host apps can never hang
        var tv = timeval(tv_sec: 0, tv_usec: 150_000)
        _ = setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        _ = setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketPath.utf8CString)
        let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
        guard pathBytes.count <= maxLen else {
            close(s)
            return false
        }
        withUnsafeMutableBytes(of: &addr.sun_path) { buf in
            for (i, b) in pathBytes.enumerated() {
                buf[i] = UInt8(bitPattern: b)
            }
        }
        let len = socklen_t(MemoryLayout<sockaddr_un>.size)
        let rc = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                connect(s, sa, len)
            }
        }
        if rc != 0 {
            close(s)
            return false
        }
        fd = s
        readBuf.removeAll(keepingCapacity: true)
        return true
    }

    /// Self-healing auto-revive if `azpinyin-daemon` was killed or LaunchAgent hasn't started yet.
    /// Rate-limited to once every 2 seconds (thread-safe); supports both per-user and system `.pkg` installs.
    @discardableResult
    static func tryReviveDaemonIfNeeded() -> Bool {
        reviveLock.lock()
        let now = ProcessInfo.processInfo.systemUptime
        if now - lastReviveTime < 2.0 {
            reviveLock.unlock()
            return false
        }
        lastReviveTime = now
        reviveLock.unlock()

        let fm = FileManager.default
        let home = fm.homeDirectoryForCurrentUser
        let candidates: [URL] = [
            home.appendingPathComponent("Library/Application Support/azpinyin/bin/azpinyin-daemon"),
            URL(fileURLWithPath: "/Library/Application Support/azpinyin/bin/azpinyin-daemon"),
        ]
        guard let bin = candidates.first(where: { fm.isExecutableFile(atPath: $0.path) }) else {
            return false
        }
        let proc = Process()
        proc.executableURL = bin
        proc.currentDirectoryURL = bin.deletingLastPathComponent().deletingLastPathComponent()
        proc.standardInput = FileHandle.nullDevice
        proc.standardOutput = FileHandle.nullDevice
        proc.standardError = FileHandle.nullDevice
        do {
            try proc.run()
            return true
        } catch {
            return false
        }
    }

    /// Non-blocking background warmup called right after `IMKServer` initializes (and when a fast-path
    /// call sees the daemon offline) so the daemon socket is ready before the first keystroke.
    static func warmUpDaemonInBackground(onReady: (() -> Void)? = nil) {
        warmupQueue.async {
            let probe = UnixIpcClient()
            if probe.sendLine("PING\n", allowReviveWait: false) != nil {
                probe.disconnect()
                if let cb = onReady {
                    DispatchQueue.main.async(execute: cb)
                }
                return
            }
            _ = tryReviveDaemonIfNeeded()
            for _ in 0..<75 {
                usleep(20_000)
                if probe.sendLine("PING\n", allowReviveWait: false) != nil {
                    probe.disconnect()
                    if let cb = onReady {
                        DispatchQueue.main.async(execute: cb)
                    }
                    return
                }
            }
            probe.disconnect()
        }
    }

    private func writeAll(_ bytes: [UInt8]) -> Bool {
        var offset = 0
        return bytes.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return false }
            while offset < bytes.count {
                let n = write(fd, base.advanced(by: offset), bytes.count - offset)
                if n > 0 {
                    offset += n
                } else if n < 0 && errno == EINTR {
                    continue
                } else {
                    return false
                }
            }
            return true
        }
    }

    private func readLine() -> String? {
        var chunk = [UInt8](repeating: 0, count: 4096)
        while true {
            if let nlIdx = readBuf.firstIndex(of: 0x0A) {
                let lineBytes = Array(readBuf[...nlIdx])
                readBuf.removeFirst(nlIdx + 1)
                return String(decoding: lineBytes, as: UTF8.self)
            }
            let n = read(fd, &chunk, chunk.count)
            if n > 0 {
                readBuf.append(contentsOf: chunk[0..<n])
            } else if n < 0 && errno == EINTR {
                continue
            } else {
                return nil
            }
        }
    }

    func sendLine(_ line: String, allowReviveWait: Bool = true) -> String? {
        ioLock.lock()
        defer { ioLock.unlock() }
        let data = Array(line.utf8)
        for attempt in 0..<2 {
            if !ensureConnected() {
                if !allowReviveWait {
                    return nil
                }
                if attempt == 0 {
                    _ = Self.tryReviveDaemonIfNeeded()
                    // Poll briefly (up to 360ms in 15ms steps) so a cold-booting daemon connects
                    // on the very first keystroke instead of giving up after a single 50ms sleep.
                    var connected = false
                    for _ in 0..<24 {
                        usleep(15_000)
                        if ensureConnected() {
                            connected = true
                            break
                        }
                    }
                    if !connected { return nil }
                } else {
                    return nil
                }
            }
            if !writeAll(data) {
                disconnectLocked()
                continue
            }
            if let resp = readLine() {
                return resp
            }
            disconnectLocked()
        }
        return nil
    }
}

/// Ultra-thin macOS IMKit controller forwarding events to `azpinyin-daemon` over Unix Domain Socket.
@objc(AzPinyinController)
final class AzPinyinController: IMKInputController {
    /// Shared persistent socket across controller instances to eliminate per-field reconnect/accept latency.
    private static let sharedIpc = UnixIpcClient()
    private var ipc: UnixIpcClient { Self.sharedIpc }
    private static let panel: CandidatePanel = {
        let p = CandidatePanel()
        p.onSelectCandidate = { _, label in
            AzPinyinController.activeController?.handlePanelSelect(label: label)
        }
        p.onPagePrev = {
            AzPinyinController.activeController?.handlePanelPage(vkey: 0x21)
        }
        p.onPageNext = {
            AzPinyinController.activeController?.handlePanelPage(vkey: 0x22)
        }
        return p
    }()

    private static weak var activeController: AzPinyinController?
    private static var cachedStatus = (chinese: true, chinesePunct: false, traditional: false, fullWidth: false)
    private static var cachedThemeId = "fluent_dark"
    private static var themeSyncedOnce = false
    private static var lastThemeSyncTime: TimeInterval = 0
    private weak var currentClient: AnyObject?

    static func warmUpPanel() {
        Self.panel.warmUpRenderer()
    }

    static func syncInitialThemeIfNeeded() {
        guard !themeSyncedOnce else { return }
        if let line = Self.sharedIpc.sendLine("GETTHEME\n", allowReviveWait: false) {
            Self.panel.applyThemeWireLine(line)
            let parts = line.trimmingCharacters(in: .newlines).split(separator: "\t", omittingEmptySubsequences: false)
            if parts.count >= 2, parts[0] == "THEME" {
                Self.cachedThemeId = wireUnesc(String(parts[1]))
            }
            themeSyncedOnce = true
            lastThemeSyncTime = ProcessInfo.processInfo.systemUptime
        }
    }

    private var isComposingLocally = false
    private var currentPreedit = ""
    private var lastAppId = ""
    private var focusSynced = false
    private var tapModifierArmed: UInt16? = nil
    private var tapModifierTime: TimeInterval = 0
    private var ctrlShiftChordArmed = false
    private var ctrlShiftChordTime: TimeInterval = 0
    private var suppressSoloUntilEmpty = false
    private var lastSecureMode = false
    private var lastValidAnchorRect: NSRect = .zero
    private var lastValidAnchorTime: TimeInterval = 0
    /// Cached anchor rect for the current active composition (start of marked text stays fixed across keystrokes #2..#N).
    private var compositionAnchorRect: NSRect? = nil
    private var pendingContextWorkItem: DispatchWorkItem? = nil

    private func syncSecureMode(force: Bool = false, allowReviveWait: Bool = true) {
        let isSecure = IsSecureEventInputEnabled()
        if force || isSecure != lastSecureMode {
            lastSecureMode = isSecure
            _ = ipc.sendLine("SECURE\t\(isSecure ? 1 : 0)\n", allowReviveWait: allowReviveWait)
        }
    }

    private func cancelPendingContextSync() {
        pendingContextWorkItem?.cancel()
        pendingContextWorkItem = nil
    }

    private func syncClientFocus(_ client: IMKTextInput, isKeystrokePath: Bool = false) {
        let appId = (client.bundleIdentifier() ?? "unknown").lowercased()
        lastAppId = appId
        let winId = computeStableWindowId(client: client, appId: appId)
        if ipc.sendLine("FOCUS\t\(wireEsc(appId))\t\(winId)\n", allowReviveWait: false) != nil {
            focusSynced = true
            syncSecureMode(force: false, allowReviveWait: false)
            if !isKeystrokePath {
                scheduleIdleThemeRefreshIfNeeded()
            }
        } else {
            focusSynced = false
            // Daemon is still cold-starting: never stall main thread;
            // wake daemon asynchronously and replay focus/theme as soon as it binds.
            UnixIpcClient.warmUpDaemonInBackground { [weak self] in
                guard let self = self, Self.activeController === self else { return }
                if self.ipc.sendLine("FOCUS\t\(wireEsc(appId))\t\(winId)\n", allowReviveWait: false) != nil {
                    self.focusSynced = true
                    self.syncSecureMode(force: false, allowReviveWait: false)
                    Self.syncInitialThemeIfNeeded()
                }
            }
        }
    }

    /// Called by AppDelegate when macOS 26 Tahoe skips `deactivateServer` on input source switch-away
    /// (e.g. pressing Ctrl+Space mid-composition to switch to ABC) or on app switch.
    static func handleExternalInputSourceSwitchAway() {
        if let ctrl = Self.activeController {
            if ctrl.isComposingLocally, let client = ctrl.currentClient as? IMKTextInput {
                client.setMarkedText(
                    "",
                    selectionRange: NSRange(location: 0, length: 0),
                    replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
                )
            }
            ctrl.cancelPendingContextSync()
            ctrl.isComposingLocally = false
            ctrl.currentPreedit = ""
            ctrl.compositionAnchorRect = nil
            ctrl.focusSynced = false
            ctrl.tapModifierArmed = nil
            ctrl.ctrlShiftChordArmed = false
            ctrl.suppressSoloUntilEmpty = false
            _ = ctrl.ipc.sendLine("BLUR\n", allowReviveWait: false)
            Self.activeController = nil
        }
        Self.panel.hidePanel()
    }

    static func handleActiveApplicationChanged(newBundleId: String?) {
        guard let ctrl = Self.activeController else {
            Self.panel.hidePanel()
            return
        }
        let nextId = (newBundleId ?? "").lowercased()
        if !nextId.isEmpty && !ctrl.lastAppId.isEmpty && nextId != ctrl.lastAppId {
            handleExternalInputSourceSwitchAway()
        }
    }

    override func activateServer(_ sender: Any!) {
        super.activateServer(sender)
        Self.activeController = self
        currentClient = sender as AnyObject
        cancelPendingContextSync()
        isComposingLocally = false
        currentPreedit = ""
        compositionAnchorRect = nil
        focusSynced = false
        tapModifierArmed = nil
        ctrlShiftChordArmed = false
        suppressSoloUntilEmpty = false

        if let client = (sender as? IMKTextInput) ?? (self.client() as? IMKTextInput) {
            currentClient = client as AnyObject
            syncClientFocus(client)
        }
    }

    override func setValue(_ value: Any!, forTag tag: Int, client sender: Any!) {
        super.setValue(value, forTag: tag, client: sender)
        Self.activeController = self
        if let client = (sender as? IMKTextInput) ?? (self.client() as? IMKTextInput) {
            currentClient = client as AnyObject
            if !focusSynced || tag == Int(kTextServiceInputModePropertyTag) {
                syncClientFocus(client)
            }
        }
    }

    override func deactivateServer(_ sender: Any!) {
        if isComposingLocally, let client = (sender as? IMKTextInput) ?? (currentClient as? IMKTextInput) {
            client.setMarkedText(
                "",
                selectionRange: NSRange(location: 0, length: 0),
                replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
            )
        }
        cancelPendingContextSync()
        isComposingLocally = false
        currentPreedit = ""
        compositionAnchorRect = nil
        focusSynced = false
        tapModifierArmed = nil
        ctrlShiftChordArmed = false
        suppressSoloUntilEmpty = false
        // Guard against macOS IMKit out-of-order lifecycle (new controller activates before old
        // controller deactivates): never send BLUR or hide panel if a newer controller is active.
        if Self.activeController === self || Self.activeController == nil {
            if Self.activeController === self {
                Self.activeController = nil
            }
            _ = ipc.sendLine("BLUR\n", allowReviveWait: false)
            Self.panel.hidePanel()
        }
        super.deactivateServer(sender)
    }

    override func inputControllerWillClose() {
        if Self.activeController === self {
            Self.activeController = nil
            _ = ipc.sendLine("BLUR\n", allowReviveWait: false)
            Self.panel.hidePanel()
        }
        super.inputControllerWillClose()
    }

    override func commitComposition(_ sender: Any!) {
        guard isComposingLocally else {
            Self.panel.hidePanel()
            return
        }
        if let client = (sender as? IMKTextInput) ?? (currentClient as? IMKTextInput) {
            client.setMarkedText(
                "",
                selectionRange: NSRange(location: 0, length: 0),
                replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
            )
        }
        _ = ipc.sendLine("BLUR\n", allowReviveWait: false)
        cancelPendingContextSync()
        isComposingLocally = false
        currentPreedit = ""
        compositionAnchorRect = nil
        Self.panel.hidePanel()
    }

    override func recognizedEvents(_ sender: Any!) -> Int {
        // Must explicitly include `.flagsChanged`, otherwise IMKit only delivers `.keyDown`
        // and solo Shift / Ctrl tap language switching never receives modifier events.
        let mask: NSEvent.EventTypeMask = [.keyDown, .flagsChanged]
        return Int(mask.rawValue)
    }

    override func handle(_ event: NSEvent!, client sender: Any!) -> Bool {
        guard let event = event, let client = (sender as? IMKTextInput) ?? (self.client() as? IMKTextInput) else { return false }
        Self.activeController = self
        currentClient = client as AnyObject
        if !focusSynced {
            syncClientFocus(client, isKeystrokePath: true)
        }

        // Detect Ctrl+Shift chord and optional solo Shift/Ctrl tap cleanly via flagsChanged:
        // - Ignores CapsLock / NumPad / Fn flags so modifiers work even with CapsLock on
        // - Guards against Shift+letter, Ctrl+Shift+F, Shift+Click/Drag, and long holds
        if event.type == .flagsChanged {
            let activeMods = event.modifierFlags.intersection([.shift, .control, .option, .command])
            let mouseDown = NSEvent.pressedMouseButtons != 0
            let now = ProcessInfo.processInfo.systemUptime

            if activeMods.contains(.option) || activeMods.contains(.command) || mouseDown {
                tapModifierArmed = nil
                ctrlShiftChordArmed = false
                suppressSoloUntilEmpty = !activeMods.isEmpty
                return false
            }

            // 1) Ctrl+Shift solo chord: arm when both Ctrl and Shift are held together (in either order)
            if activeMods == [.control, .shift] {
                tapModifierArmed = nil
                if !suppressSoloUntilEmpty && !ctrlShiftChordArmed {
                    ctrlShiftChordArmed = true
                    ctrlShiftChordTime = now
                }
                return false
            }

            // If we just left [.control, .shift] without any intervening keyDown, trigger Ctrl+Shift toggle
            if ctrlShiftChordArmed {
                let elapsed = now - ctrlShiftChordTime
                ctrlShiftChordArmed = false
                tapModifierArmed = nil
                suppressSoloUntilEmpty = !activeMods.isEmpty
                if elapsed < 0.85 {
                    _ = dispatchKey(vkey: 0xA0, ch: nil, mods: 3, pressed: false, client: client)
                }
                return false
            }

            if suppressSoloUntilEmpty {
                if activeMods.isEmpty {
                    suppressSoloUntilEmpty = false
                }
                tapModifierArmed = nil
                return false
            }

            // 2) Optional solo Shift / Ctrl tap (off by default on macOS; user-configurable in Settings)
            switch event.keyCode {
            case 56, 60: // LeftShift / RightShift
                if activeMods == .shift {
                    if tapModifierArmed == nil {
                        tapModifierArmed = event.keyCode == 60 ? 0xA1 : 0xA0
                        tapModifierTime = now
                    }
                } else if activeMods.isEmpty, let vk = tapModifierArmed {
                    let elapsed = now - tapModifierTime
                    tapModifierArmed = nil
                    if elapsed < 0.45 {
                        _ = dispatchKey(vkey: vk, ch: nil, mods: 0, pressed: false, client: client)
                    }
                } else {
                    tapModifierArmed = nil
                }
            case 59, 62: // LeftControl / RightControl
                if activeMods == .control {
                    if tapModifierArmed == nil {
                        tapModifierArmed = event.keyCode == 62 ? 0xA3 : 0xA2
                        tapModifierTime = now
                    }
                } else if activeMods.isEmpty, let vk = tapModifierArmed {
                    let elapsed = now - tapModifierTime
                    tapModifierArmed = nil
                    if elapsed < 0.45 {
                        _ = dispatchKey(vkey: vk, ch: nil, mods: 0, pressed: false, client: client)
                    }
                } else {
                    tapModifierArmed = nil
                }
            default:
                tapModifierArmed = nil
            }
            return false
        }

        guard event.type == .keyDown else { return false }
        tapModifierArmed = nil
        ctrlShiftChordArmed = false
        if !event.modifierFlags.intersection([.shift, .control, .option, .command]).isEmpty {
            suppressSoloUntilEmpty = true
        }

        let mods = encodeModifiers(event.modifierFlags)
        // MacBook ergonomics: Ctrl+Backspace while composing maps to Forward Delete (0x2E) for DeleteUserCandidate
        let vkey: UInt16
        if isComposingLocally && Int(event.keyCode) == kVK_Delete && mods == 1 {
            vkey = 0x2E
        } else {
            vkey = mapMacKeyCodeToVk(event.keyCode)
        }
        let ch = resolveEventChar(event, mods: mods)

        // Keep keystroke #1 free of slow cross-process `attributedSubstring` XPC calls:
        // - For letters `a`..`z`, preceding context is fetched asynchronously right after keystroke #1 renders.
        // - For digit-adjacent punctuation (`.` `:` `,` `/`), only query when Chinese punctuation is active.
        let isDigitPunct = ch == "." || ch == ":" || ch == "," || ch == "/"
        if !isComposingLocally {
            syncSecureMode()
        }
        if !isComposingLocally && mods == 0 && isDigitPunct
            && Self.cachedStatus.chinese && Self.cachedStatus.chinesePunct
        {
            if let ctx = extractPrecedingContext(client: client, beforeMarkedText: false), !ctx.isEmpty {
                _ = ipc.sendLine("CTX\t\(wireEsc(ctx))\n", allowReviveWait: false)
            }
        }

        return dispatchKey(vkey: vkey, ch: ch, mods: mods, pressed: true, client: client)
    }

    // MARK: - Native macOS Menu Bar Menu (Apple HIG style + SF Symbols)

    private func applySymbol(_ item: NSMenuItem, name: String) {
        if #available(macOS 11.0, *) {
            if let img = NSImage(systemSymbolName: name, accessibilityDescription: nil) {
                img.isTemplate = true
                item.image = img
            }
        }
    }

    override func menu() -> NSMenu! {
        let m = NSMenu(title: "azpinyin")
        let st = queryCurrentStatus()
        let activeThemeId = queryCurrentThemeId()

        // Native non-interactive status header for instant mode visibility without a second menu bar icon
        var statusParts: [String] = []
        if st.chinese {
            statusParts.append(st.traditional ? "繁体中文" : "简体中文")
            statusParts.append(st.chinesePunct ? "中文标点" : "英文标点")
        } else {
            statusParts.append("English")
        }
        if st.fullWidth {
            statusParts.append("全角")
        }
        let headerItem = NSMenuItem(
            title: "当前：\(statusParts.joined(separator: " · "))",
            action: nil,
            keyEquivalent: ""
        )
        headerItem.isEnabled = false
        m.addItem(headerItem)
        m.addItem(.separator())

        let langItem = NSMenuItem(
            title: st.chinese ? "中文模式" : "英文模式（点击切回中文）",
            action: #selector(menuToggleLanguage(_:)),
            keyEquivalent: ""
        )
        langItem.target = self
        langItem.state = st.chinese ? .on : .off
        applySymbol(langItem, name: "globe")
        m.addItem(langItem)

        let tradItem = NSMenuItem(
            title: "繁体中文",
            action: #selector(menuToggleTraditional(_:)),
            keyEquivalent: "f"
        )
        tradItem.keyEquivalentModifierMask = [.control, .shift]
        tradItem.target = self
        tradItem.state = st.traditional ? .on : .off
        applySymbol(tradItem, name: "character.book.closed")
        m.addItem(tradItem)

        let punctItem = NSMenuItem(
            title: "中文标点",
            action: #selector(menuTogglePunctuation(_:)),
            keyEquivalent: "."
        )
        punctItem.keyEquivalentModifierMask = [.control]
        punctItem.target = self
        punctItem.state = st.chinesePunct ? .on : .off
        applySymbol(punctItem, name: "quote.opening")
        m.addItem(punctItem)

        let fwItem = NSMenuItem(
            title: "全角字符",
            action: #selector(menuToggleFullWidth(_:)),
            keyEquivalent: " "
        )
        fwItem.keyEquivalentModifierMask = [.shift]
        fwItem.target = self
        fwItem.state = st.fullWidth ? .on : .off
        applySymbol(fwItem, name: "textformat")
        m.addItem(fwItem)

        m.addItem(.separator())

        let themeMenuItem = NSMenuItem(title: "候选框主题", action: nil, keyEquivalent: "")
        applySymbol(themeMenuItem, name: "paintpalette")
        let themeSub = NSMenu(title: "候选框主题")
        // Dedicated @objc selectors per preset: macOS IMKit serializes NSMenu across XPC to
        // TextInputMenuAgent and drops `representedObject` (and passes an NSDictionary as sender).
        let presets: [(String, String, Selector)] = [
            ("fluent_dark", "Fluent Dark", #selector(menuSelectThemeFluentDark(_:))),
            ("fluent_light", "Fluent Light", #selector(menuSelectThemeFluentLight(_:))),
            ("tokyo_night", "Tokyo Night", #selector(menuSelectThemeTokyoNight(_:))),
            ("catppuccin_latte", "Catppuccin Latte", #selector(menuSelectThemeCatppuccinLatte(_:))),
        ]
        for (id, title, sel) in presets {
            let item = NSMenuItem(title: title, action: sel, keyEquivalent: "")
            item.target = self
            item.state = (id == activeThemeId) ? .on : .off
            themeSub.addItem(item)
        }
        themeMenuItem.submenu = themeSub
        m.addItem(themeMenuItem)

        m.addItem(.separator())

        let settingsItem = NSMenuItem(
            title: "设置中心…",
            action: #selector(menuOpenSettings(_:)),
            keyEquivalent: ","
        )
        settingsItem.keyEquivalentModifierMask = [.command]
        settingsItem.target = self
        applySymbol(settingsItem, name: "gearshape")
        m.addItem(settingsItem)

        let reloadItem = NSMenuItem(
            title: "重新加载配置",
            action: #selector(menuReloadConfig(_:)),
            keyEquivalent: ""
        )
        reloadItem.target = self
        applySymbol(reloadItem, name: "arrow.clockwise")
        m.addItem(reloadItem)

        return m
    }

    @objc private func menuToggleLanguage(_ sender: Any?) {
        _ = ipc.sendLine("TOGGLE_LANG\n")
        if isComposingLocally, let client = currentClient as? IMKTextInput {
            client.setMarkedText("", selectionRange: NSRange(location: 0, length: 0), replacementRange: NSRange(location: NSNotFound, length: NSNotFound))
            isComposingLocally = false
            currentPreedit = ""
        }
        showPendingPopupIfAny()
    }

    @objc private func menuTogglePunctuation(_ sender: Any?) {
        _ = ipc.sendLine("TOGGLE_PUNCT\n")
        showPendingPopupIfAny()
    }

    @objc private func menuToggleTraditional(_ sender: Any?) {
        _ = ipc.sendLine("TOGGLE_TRAD\n")
        showPendingPopupIfAny()
    }

    @objc private func menuToggleFullWidth(_ sender: Any?) {
        _ = ipc.sendLine("TOGGLE_FULLWIDTH\n")
        showPendingPopupIfAny()
    }

    private func applyThemePreset(_ presetId: String) {
        _ = ipc.sendLine("SETTHEME\t\(wireEsc(presetId))\n")
        syncThemeFromDaemon()
    }

    @objc private func menuSelectThemeFluentDark(_ sender: Any?) {
        applyThemePreset("fluent_dark")
    }

    @objc private func menuSelectThemeFluentLight(_ sender: Any?) {
        applyThemePreset("fluent_light")
    }

    @objc private func menuSelectThemeTokyoNight(_ sender: Any?) {
        applyThemePreset("tokyo_night")
    }

    @objc private func menuSelectThemeCatppuccinLatte(_ sender: Any?) {
        applyThemePreset("catppuccin_latte")
    }

    @objc private func menuReloadConfig(_ sender: Any?) {
        _ = ipc.sendLine("RELOAD\n")
        syncThemeFromDaemon()
    }

    @objc private func menuOpenSettings(_ sender: Any?) {
        let helperInBundle = Bundle.main.bundleURL
            .appendingPathComponent("Contents/Helpers/AzPinyinSettings.app")
        let home = FileManager.default.homeDirectoryForCurrentUser
        let fallbackApp = home
            .appendingPathComponent("Library/Application Support/azpinyin/AzPinyinSettings.app")
        let targetUrl = FileManager.default.fileExists(atPath: helperInBundle.path) ? helperInBundle : fallbackApp

        if FileManager.default.fileExists(atPath: targetUrl.path) {
            let cfg = NSWorkspace.OpenConfiguration()
            cfg.activates = true
            NSWorkspace.shared.openApplication(at: targetUrl, configuration: cfg, completionHandler: nil)
        } else {
            // Fallback: open config.toml in default editor if settings app isn't bundled yet
            let cfgFile = home.appendingPathComponent("Library/Application Support/azpinyin/config.toml")
            NSWorkspace.shared.open(cfgFile)
        }
    }

    // MARK: - In-Process Zero-Permission Mouse Click Handling

    private func handlePanelSelect(label: String) {
        guard let client = currentClient as? IMKTextInput, let ch = label.first else { return }
        _ = dispatchKey(vkey: Self.vkUnknown, ch: ch, mods: 0, pressed: true, client: client)
    }

    private func handlePanelPage(vkey: UInt16) {
        guard let client = currentClient as? IMKTextInput else { return }
        _ = dispatchKey(vkey: vkey, ch: nil, mods: 0, pressed: true, client: client)
    }

    // MARK: - Core Dispatch & Caret / Context Helpers

    private func dispatchKey(vkey: UInt16, ch: Character?, mods: UInt8, pressed: Bool, client: IMKTextInput) -> Bool {
        let cp = ch?.unicodeScalars.first?.value ?? 0

        // Single round-trip KEYP -> KEYPOP: eliminates extra GETPOPUP IPC and avoids querying caret rect
        // before `setMarkedText` (which caused left-edge flash on keystroke #1 and wasted XPC on Space commit).
        let cmd = "KEYP\t\(vkey)\t\(cp)\t\(mods)\t\(pressed ? 1 : 0)\t0,0,1,20\n"
        guard let resp = ipc.sendLine(cmd) else {
            // Daemon offline: fail open cleanly without leaving ghost markedText
            if isComposingLocally {
                client.setMarkedText(
                    "",
                    selectionRange: NSRange(location: 0, length: 0),
                    replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
                )
                isComposingLocally = false
                currentPreedit = ""
                Self.panel.hidePanel()
            }
            return false
        }
        let parts = resp.trimmingCharacters(in: .newlines).split(separator: "\t", omittingEmptySubsequences: false)
        guard parts.count >= 14, parts[0] == "KEYPOP" else { return false }

        let handled = parts[1] == "1"
        let preedit = wireUnesc(String(parts[2]))
        let hasCommit = parts[3] == "1"
        let commitText = wireUnesc(String(parts[4]))
        let popupVisible = parts[5] == "1"

        // Keep cached status fresh for zero-IPC digit-punctuation & menu checks
        let langBadge = wireUnesc(String(parts[7]))
        let punctBadge = wireUnesc(String(parts[8]))
        if !langBadge.isEmpty {
            Self.cachedStatus = (
                chinese: langBadge != "英",
                chinesePunct: punctBadge.hasPrefix("中标"),
                traditional: langBadge == "繁",
                fullWidth: punctBadge.contains("全")
            )
        }

        if !preedit.isEmpty {
            let startedNewComposition = !isComposingLocally
            if hasCommit {
                cancelPendingContextSync()
                compositionAnchorRect = nil
                client.insertText(commitText, replacementRange: NSRange(location: NSNotFound, length: NSNotFound))
            } else if !startedNewComposition {
                // Keystroke #2+ arrived quickly: cancel any deferred context-sync XPC so fast typists never stall
                cancelPendingContextSync()
            }
            isComposingLocally = true
            currentPreedit = preedit
            let attr = NSAttributedString(
                string: preedit,
                attributes: [.underlineStyle: NSUnderlineStyle.single.rawValue]
            )
            // MUST call `setMarkedText` BEFORE `queryAnchorRect`: without an active marked range,
            // Chromium/Electron/WebKit/AppKit return index 0 (x=0 left edge of window/screen) on keystroke #1!
            client.setMarkedText(
                attr,
                selectionRange: NSRange(location: preedit.utf16.count, length: 0),
                replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
            )
            if popupVisible {
                // Reuse cached composition anchor on keystrokes #2..#N to eliminate redundant cross-process XPCs
                let anchorRect: NSRect
                if let cached = compositionAnchorRect {
                    anchorRect = cached
                } else {
                    let queried = queryAnchorRect(client: client)
                    if !isDegenerateAnchorRect(queried) && !isSuspiciousLeftEdge(queried) {
                        compositionAnchorRect = queried
                    }
                    anchorRect = queried
                }
                Self.panel.updateFromPopupParts(parts.dropFirst(5), anchorRect: anchorRect)
            } else {
                Self.panel.hidePanel()
            }
            if startedNewComposition {
                scheduleAsyncContextSync(client: client)
            }
        } else {
            cancelPendingContextSync()
            compositionAnchorRect = nil
            // Hide panel IMMEDIATELY before `insertText` for instant Space-commit responsiveness
            if !popupVisible {
                Self.panel.hidePanel()
            }
            if hasCommit {
                client.insertText(commitText, replacementRange: NSRange(location: NSNotFound, length: NSNotFound))
                isComposingLocally = false
                currentPreedit = ""
            } else if isComposingLocally {
                client.setMarkedText(
                    "",
                    selectionRange: NSRange(location: 0, length: 0),
                    replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
                )
                isComposingLocally = false
                currentPreedit = ""
            }
            if handled && popupVisible {
                let anchorRect = queryAnchorRect(client: client)
                Self.panel.updateFromPopupParts(parts.dropFirst(5), anchorRect: anchorRect)
            }
        }
        return handled
    }

    private func scheduleAsyncContextSync(client: IMKTextInput) {
        cancelPendingContextSync()
        let clientObj = client as AnyObject
        // Defer 35ms (after WindowServer composites keystroke #1's panel) and auto-cancel if
        // keystroke #2 or Space arrives sooner — prevents `attributedSubstring` XPC from stalling keystroke #1!
        let work = DispatchWorkItem { [weak self, weak clientObj] in
            guard let self = self,
                  self.isComposingLocally,
                  Self.activeController === self,
                  let obj = clientObj,
                  self.currentClient === obj,
                  let activeClient = obj as? IMKTextInput
            else {
                return
            }
            self.pendingContextWorkItem = nil
            if let ctx = self.extractPrecedingContext(client: activeClient, beforeMarkedText: true), !ctx.isEmpty {
                _ = self.ipc.sendLine("CTX\t\(wireEsc(ctx))\n", allowReviveWait: false)
            }
        }
        pendingContextWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.035, execute: work)
    }

    private func showPendingPopupIfAny() {
        let anchorRect: NSRect
        if let client = currentClient as? IMKTextInput {
            anchorRect = queryAnchorRect(client: client)
        } else {
            let pt = NSEvent.mouseLocation
            anchorRect = NSRect(x: pt.x, y: pt.y, width: 2, height: 22)
        }
        if let popupLine = ipc.sendLine("GETPOPUP\n") {
            Self.panel.updateFromWireLine(popupLine, anchorRect: anchorRect)
        }
    }

    private func scheduleIdleThemeRefreshIfNeeded() {
        let now = ProcessInfo.processInfo.systemUptime
        guard !Self.themeSyncedOnce || now - Self.lastThemeSyncTime >= 3.0 else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
            guard let self = self, !self.isComposingLocally else { return }
            self.syncThemeFromDaemon(allowReviveWait: false)
        }
    }

    private func syncThemeFromDaemon(allowReviveWait: Bool = true) {
        if let line = ipc.sendLine("GETTHEME\n", allowReviveWait: allowReviveWait) {
            Self.panel.applyThemeWireLine(line)
            let parts = line.trimmingCharacters(in: .newlines).split(separator: "\t", omittingEmptySubsequences: false)
            if parts.count >= 2, parts[0] == "THEME" {
                Self.cachedThemeId = wireUnesc(String(parts[1]))
            }
            Self.themeSyncedOnce = true
            Self.lastThemeSyncTime = ProcessInfo.processInfo.systemUptime
        }
    }

    private func queryCurrentStatus() -> (chinese: Bool, chinesePunct: Bool, traditional: Bool, fullWidth: Bool) {
        guard let line = ipc.sendLine("GETSTATUS\n", allowReviveWait: false) else {
            UnixIpcClient.warmUpDaemonInBackground()
            return Self.cachedStatus
        }
        let parts = line.trimmingCharacters(in: .newlines).split(separator: "\t", omittingEmptySubsequences: false)
        guard parts.count >= 5, parts[0] == "STATUS" else { return Self.cachedStatus }
        let st = (parts[1] == "1", parts[2] == "1", parts[3] == "1", parts[4] == "1")
        Self.cachedStatus = st
        return st
    }

    private func queryCurrentThemeId() -> String {
        guard let line = ipc.sendLine("GETTHEME\n", allowReviveWait: false) else {
            return Self.cachedThemeId
        }
        let parts = line.trimmingCharacters(in: .newlines).split(separator: "\t", omittingEmptySubsequences: false)
        guard parts.count >= 2, parts[0] == "THEME" else { return Self.cachedThemeId }
        let id = wireUnesc(String(parts[1]))
        Self.cachedThemeId = id
        return id
    }

    private func isDegenerateAnchorRect(_ r: NSRect) -> Bool {
        if !r.origin.x.isFinite || !r.origin.y.isFinite || !r.size.width.isFinite || !r.size.height.isFinite {
            return true
        }
        if r.origin.x == 0 && r.origin.y == 0 {
            return true
        }
        if r.origin.x == 0 && r.size.width <= 0 && r.size.height <= 0 {
            return true
        }
        return false
    }

    private func isSuspiciousLeftEdge(_ r: NSRect) -> Bool {
        r.origin.x == 0 && r.size.width <= 1
    }

    private func queryAnchorRect(client: IMKTextInput) -> NSRect {
        var lineRect = NSRect.zero
        _ = client.attributes(forCharacterIndex: 0, lineHeightRectangle: &lineRect)
        if isDegenerateAnchorRect(lineRect) || isSuspiciousLeftEdge(lineRect) {
            let mr = client.markedRange()
            if mr.location != NSNotFound {
                let r = client.firstRect(forCharacterRange: NSRange(location: mr.location, length: 0), actualRange: nil)
                if !isDegenerateAnchorRect(r) && !isSuspiciousLeftEdge(r) {
                    lineRect = r
                } else if isDegenerateAnchorRect(lineRect) && !isDegenerateAnchorRect(r) {
                    lineRect = r
                }
            }
        }
        if isDegenerateAnchorRect(lineRect) || isSuspiciousLeftEdge(lineRect) {
            let sr = client.selectedRange()
            if sr.location != NSNotFound {
                let r = client.firstRect(forCharacterRange: NSRange(location: sr.location, length: 0), actualRange: nil)
                if !isDegenerateAnchorRect(r) && !isSuspiciousLeftEdge(r) {
                    lineRect = r
                } else if isDegenerateAnchorRect(lineRect) && !isDegenerateAnchorRect(r) {
                    lineRect = r
                }
            }
        }
        if !isDegenerateAnchorRect(lineRect) {
            lastValidAnchorRect = lineRect
            lastValidAnchorTime = ProcessInfo.processInfo.systemUptime
            return lineRect
        }
        let now = ProcessInfo.processInfo.systemUptime
        if !isDegenerateAnchorRect(lastValidAnchorRect) && now - lastValidAnchorTime < 2.0 {
            return lastValidAnchorRect
        }
        let mouse = NSEvent.mouseLocation
        return NSRect(x: mouse.x, y: mouse.y, width: 2, height: 22)
    }

    private func extractPrecedingContext(client: IMKTextInput, beforeMarkedText: Bool) -> String? {
        let anchorLoc: Int
        if beforeMarkedText {
            let mr = client.markedRange()
            if mr.location != NSNotFound && mr.location > 0 {
                anchorLoc = mr.location
            } else {
                let sr = client.selectedRange()
                guard sr.location != NSNotFound, sr.location > 0 else { return nil }
                anchorLoc = sr.location
            }
        } else {
            let sel = client.selectedRange()
            guard sel.location != NSNotFound, sel.location > 0 else { return nil }
            anchorLoc = sel.location
        }
        let lookback = min(12, anchorLoc)
        let range = NSRange(location: anchorLoc - lookback, length: lookback)
        guard let raw = client.attributedSubstring(from: range)?.string, !raw.isEmpty else {
            return nil
        }
        let breakers = CharacterSet(charactersIn: "\r\n\t。！？，；：.!?,;:")
        let tail = raw.components(separatedBy: breakers).last?.trimmingCharacters(in: .whitespaces) ?? ""
        guard !tail.isEmpty else { return nil }
        return String(tail.suffix(10))
    }

    private func computeStableWindowId(client: IMKTextInput, appId: String) -> UInt64 {
        let rawKey: String
        if let unique = client.uniqueClientIdentifierString(), !unique.isEmpty {
            rawKey = "\(appId)::\(unique)"
        } else {
            rawKey = "\(appId)#\(client.windowLevel())"
        }
        return fnv1a64(rawKey)
    }

    private func encodeModifiers(_ flags: NSEvent.ModifierFlags) -> UInt8 {
        var m: UInt8 = 0
        if flags.contains(.control) { m |= 1 }
        if flags.contains(.shift) { m |= 2 }
        if flags.contains(.option) { m |= 4 }
        if flags.contains(.command) { m |= 8 }
        return m
    }

    private static let vkUnknown: UInt16 = 0

    private func isPrintableInputChar(_ ch: Character) -> Bool {
        guard let scalar = ch.unicodeScalars.first else { return false }
        let v = scalar.value
        // Exclude ASCII control bytes, DEL, and macOS NSEvent function-key PUA range (0xF700..0xF8FF)
        return v >= 0x20 && v != 0x7F && !(0xF700...0xF8FF).contains(v)
    }

    private func resolveEventChar(_ event: NSEvent, mods: UInt8) -> Character? {
        // Text channel only: returns printable character text (never control/function-key PUA scalars).
        // When Control is held, macOS reports ASCII control bytes (< 0x20) in `event.characters`, so
        // fall back to `charactersIgnoringModifiers` for shortcuts like Ctrl+.
        if (mods & 1) != 0 {
            if let ch = event.charactersIgnoringModifiers?.first, isPrintableInputChar(ch) {
                return ch
            }
            return nil
        }
        if let ch = event.characters?.first, isPrintableInputChar(ch) {
            return ch
        }
        return nil
    }

    /// Physical control-key channel ONLY (`kVK_*` -> Win32 `VK_*`).
    /// Never performs ASCII-to-VK fallback: unlisted keys (quotes, punctuation, symbols, numpad ops)
    /// return `vkUnknown` (0) and travel purely through the character channel (`resolveEventChar`).
    private func mapMacKeyCodeToVk(_ keyCode: UInt16) -> UInt16 {
        switch Int(keyCode) {
        // Control & navigation keys
        case kVK_Delete: return 0x08
        case kVK_Tab: return 0x09
        case kVK_Return, kVK_ANSI_KeypadEnter: return 0x0D
        case kVK_CapsLock: return 0x14
        case kVK_Escape: return 0x1B
        case kVK_Space: return 0x20
        case kVK_PageUp: return 0x21
        case kVK_PageDown: return 0x22
        case kVK_End: return 0x23
        case kVK_Home: return 0x24
        case kVK_LeftArrow: return 0x25
        case kVK_UpArrow: return 0x26
        case kVK_RightArrow: return 0x27
        case kVK_DownArrow: return 0x28
        case kVK_ForwardDelete: return 0x2E

        // Keymap-bound punctuation (paging / word-edge / Ctrl+.)
        case kVK_ANSI_Comma: return 0xBC
        case kVK_ANSI_Period: return 0xBE
        case kVK_ANSI_Minus: return 0xBD
        case kVK_ANSI_Equal: return 0xBB
        case kVK_ANSI_LeftBracket: return 0xDB
        case kVK_ANSI_RightBracket: return 0xDD

        // Explicit physical ANSI digits (0-9)
        case kVK_ANSI_0: return 0x30
        case kVK_ANSI_1: return 0x31
        case kVK_ANSI_2: return 0x32
        case kVK_ANSI_3: return 0x33
        case kVK_ANSI_4: return 0x34
        case kVK_ANSI_5: return 0x35
        case kVK_ANSI_6: return 0x36
        case kVK_ANSI_7: return 0x37
        case kVK_ANSI_8: return 0x38
        case kVK_ANSI_9: return 0x39

        // Explicit physical ANSI letters (A-Z, needed for Ctrl/Alt/Meta shortcuts like Ctrl+Shift+F)
        case kVK_ANSI_A: return 0x41
        case kVK_ANSI_B: return 0x42
        case kVK_ANSI_C: return 0x43
        case kVK_ANSI_D: return 0x44
        case kVK_ANSI_E: return 0x45
        case kVK_ANSI_F: return 0x46
        case kVK_ANSI_G: return 0x47
        case kVK_ANSI_H: return 0x48
        case kVK_ANSI_I: return 0x49
        case kVK_ANSI_J: return 0x4A
        case kVK_ANSI_K: return 0x4B
        case kVK_ANSI_L: return 0x4C
        case kVK_ANSI_M: return 0x4D
        case kVK_ANSI_N: return 0x4E
        case kVK_ANSI_O: return 0x4F
        case kVK_ANSI_P: return 0x50
        case kVK_ANSI_Q: return 0x51
        case kVK_ANSI_R: return 0x52
        case kVK_ANSI_S: return 0x53
        case kVK_ANSI_T: return 0x54
        case kVK_ANSI_U: return 0x55
        case kVK_ANSI_V: return 0x56
        case kVK_ANSI_W: return 0x57
        case kVK_ANSI_X: return 0x58
        case kVK_ANSI_Y: return 0x59
        case kVK_ANSI_Z: return 0x5A

        default:
            return Self.vkUnknown
        }
    }
}

private func fnv1a64(_ s: String) -> UInt64 {
    var hash: UInt64 = 0xcbf29ce484222325
    for b in s.utf8 {
        hash ^= UInt64(b)
        hash = hash &* 0x100000001b3
    }
    return hash
}

func wireEsc(_ s: String) -> String {
    s.replacingOccurrences(of: "\\", with: "\\\\")
        .replacingOccurrences(of: "\t", with: "\\t")
        .replacingOccurrences(of: "\n", with: "\\n")
        .replacingOccurrences(of: "\r", with: "\\r")
        .replacingOccurrences(of: "|", with: "\\p")
}

func wireUnesc(_ s: String) -> String {
    var out = ""
    var it = s.makeIterator()
    while let ch = it.next() {
        if ch == "\\", let nxt = it.next() {
            switch nxt {
            case "t": out.append("\t")
            case "n": out.append("\n")
            case "r": out.append("\r")
            case "p": out.append("|")
            case "\\": out.append("\\")
            default: out.append(nxt)
            }
        } else {
            out.append(ch)
        }
    }
    return out
}

final class AzPinyinAppDelegate: NSObject, NSApplicationDelegate {
    private var appSwitchObserver: NSObjectProtocol?

    func applicationDidFinishLaunching(_ notification: Notification) {
        let notifName = Notification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String)
        // Must use `.deliverImmediately` because `AzPinyin.app` is `LSBackgroundOnly=true`;
        // the default `.coalesce` behavior can delay or drop notifications when backgrounded.
        DistributedNotificationCenter.default().addObserver(
            self,
            selector: #selector(handleInputSourceChanged(_:)),
            name: notifName,
            object: nil,
            suspensionBehavior: .deliverImmediately
        )

        appSwitchObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { note in
            let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            AzPinyinController.handleActiveApplicationChanged(newBundleId: app?.bundleIdentifier)
        }
    }

    @objc private func handleInputSourceChanged(_ notification: Notification) {
        let check = {
            guard let cur = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue(),
                  let raw = TISGetInputSourceProperty(cur, kTISPropertyInputSourceID)
            else {
                return
            }
            let sid = Unmanaged<CFString>.fromOpaque(raw).takeUnretainedValue() as String
            if !sid.hasPrefix("dev.azpinyin.inputmethod.AzPinyin") {
                AzPinyinController.handleExternalInputSourceSwitchAway()
            }
        }
        if Thread.isMainThread {
            check()
        } else {
            DispatchQueue.main.async(execute: check)
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        DistributedNotificationCenter.default().removeObserver(self)
        if let obs = appSwitchObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(obs)
            appSwitchObserver = nil
        }
    }
}

@main
enum AzPinyinApp {
    /// Strong static retention is mandatory: under `-O`, a local `IMKServer` gets ARC-deallocated immediately!
    private static var server: IMKServer?
    private static let appDelegate = AzPinyinAppDelegate()

    static func main() {
        signal(SIGPIPE, SIG_IGN)
        let bundleId = Bundle.main.bundleIdentifier ?? "dev.azpinyin.inputmethod.AzPinyin"

        // Called by `.pkg` postinstall / `install-macos.sh` to register (and optionally enable)
        // the input source immediately via Carbon TIS without requiring logout/reboot.
        if CommandLine.arguments.contains("--register") {
            let url = Bundle.main.bundleURL as CFURL
            let regStatus = TISRegisterInputSource(url)
            print("TISRegisterInputSource(\(Bundle.main.bundleURL.path)) = \(regStatus)")

            if CommandLine.arguments.contains("--enable") {
                let filter: [CFString: Any] = [kTISPropertyBundleID: bundleId]
                var sources: [TISInputSource] = []
                for attempt in 0..<5 {
                    if let list = TISCreateInputSourceList(filter as CFDictionary, true)?
                        .takeRetainedValue() as? [TISInputSource],
                       !list.isEmpty
                    {
                        sources = list
                        break
                    }
                    if attempt < 4 {
                        usleep(100_000)
                    }
                }

                // Enable parent input method bundle first, then child input mode(s).
                // Never skip based on kTISPropertyInputSourceIsEnabled (macOS reports default
                // metadata true before user activation, see rime/squirrel#1212).
                let modeType = kTISTypeKeyboardInputMode as String
                let sorted = sources.sorted { a, b in
                    let ta = Self.tisStringProperty(a, kTISPropertyInputSourceType) ?? ""
                    let tb = Self.tisStringProperty(b, kTISPropertyInputSourceType) ?? ""
                    return (ta != modeType) && (tb == modeType)
                }

                print("TISCreateInputSourceList(\(bundleId)) found \(sorted.count) source(s)")
                for src in sorted {
                    let sid = Self.tisStringProperty(src, kTISPropertyInputSourceID) ?? "<unknown>"
                    let stype = Self.tisStringProperty(src, kTISPropertyInputSourceType) ?? "<unknown>"
                    let name = Self.tisStringProperty(src, kTISPropertyLocalizedName) ?? "<nil>"
                    let iconUrl = Self.tisURLProperty(src, kTISPropertyIconImageURL)?.path ?? "<nil>"
                    let rc = TISEnableInputSource(src)
                    print("TISEnableInputSource(\(sid) [\(stype)] name=\"\(name)\" icon=\"\(iconUrl)\") = \(rc)")
                }
            }
            exit(regStatus == noErr ? 0 : 1)
        }

        let app = NSApplication.shared
        app.delegate = Self.appDelegate
        Self.server = IMKServer(name: "AzPinyin_Connection", bundleIdentifier: bundleId)
        UnixIpcClient.warmUpDaemonInBackground {
            AzPinyinController.syncInitialThemeIfNeeded()
        }
        DispatchQueue.main.async {
            AzPinyinController.warmUpPanel()
            AzPinyinController.syncInitialThemeIfNeeded()
        }
        app.run()
    }

    private static func tisStringProperty(_ src: TISInputSource, _ key: CFString) -> String? {
        guard let raw = TISGetInputSourceProperty(src, key) else { return nil }
        return Unmanaged<CFString>.fromOpaque(raw).takeUnretainedValue() as String
    }

    private static func tisURLProperty(_ src: TISInputSource, _ key: CFString) -> URL? {
        guard let raw = TISGetInputSourceProperty(src, key) else { return nil }
        return Unmanaged<CFURL>.fromOpaque(raw).takeUnretainedValue() as URL
    }
}
