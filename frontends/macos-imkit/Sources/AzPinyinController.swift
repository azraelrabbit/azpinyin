import Cocoa
import InputMethodKit

/// Persistent Unix Domain Socket client talking to `azpinyin-daemon` (/tmp/azpinyin-<user>.sock).
/// Zero TCP ports, auto-reconnects cleanly, fails open if daemon is restarting.
final class UnixIpcClient {
    private var fd: Int32 = -1
    private let socketPath: String

    init() {
        let user = ProcessInfo.processInfo.environment["USER"] ?? "default"
        let safe = user.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_" || $0 == "-") }
        self.socketPath = "/tmp/azpinyin-\(safe.isEmpty ? "default" : safe).sock"
    }

    deinit {
        disconnect()
    }

    func disconnect() {
        if fd >= 0 {
            close(fd)
            fd = -1
        }
    }

    private func ensureConnected() -> Bool {
        if fd >= 0 { return true }
        let s = socket(AF_UNIX, SOCK_STREAM, 0)
        guard s >= 0 else { return false }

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
        return true
    }

    func sendLine(_ line: String) -> String? {
        for _ in 0..<2 {
            guard ensureConnected() else { return nil }
            let data = Array(line.utf8)
            let written = data.withUnsafeBytes { raw -> Int in
                guard let base = raw.baseAddress else { return -1 }
                return write(fd, base, data.count)
            }
            if written != data.count {
                disconnect()
                continue
            }
            var out = [UInt8]()
            var byte: UInt8 = 0
            while true {
                let n = read(fd, &byte, 1)
                if n <= 0 {
                    disconnect()
                    break
                }
                out.append(byte)
                if byte == 0x0A { // '\n'
                    return String(decoding: out, as: UTF8.self)
                }
            }
        }
        return nil
    }
}

/// Ultra-thin macOS IMKit controller forwarding events to `azpinyin-daemon` over Unix Domain Socket.
@objc(AzPinyinController)
final class AzPinyinController: IMKInputController {
    private let ipc = UnixIpcClient()
    private static let panel = CandidatePanel()
    private var shiftTapArmed: UInt16? = nil

    override func activateServer(_ sender: Any!) {
        super.activateServer(sender)
        guard let client = sender as? IMKTextInput else { return }
        let appId = client.bundleIdentifier() ?? "unknown"
        let winId = UInt64(bitPattern: Int64(ObjectIdentifier(sender as AnyObject).hashValue))
        _ = ipc.sendLine("FOCUS\t\(wireEsc(appId))\t\(winId)\n")
    }

    override func deactivateServer(_ sender: Any!) {
        _ = ipc.sendLine("BLUR\n")
        Self.panel.hidePanel()
        super.deactivateServer(sender)
    }

    override func handle(_ event: NSEvent!, client sender: Any!) -> Bool {
        guard let event = event, let client = sender as? IMKTextInput else { return false }

        // Detect solo Shift tap cleanly via flagsChanged without breaking Shift+Click/Shift+A
        if event.type == .flagsChanged {
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            if event.keyCode == 56 || event.keyCode == 60 { // LeftShift / RightShift
                if flags == .shift {
                    shiftTapArmed = event.keyCode == 60 ? 0xA1 : 0xA0
                } else if flags.isEmpty, let vk = shiftTapArmed {
                    shiftTapArmed = nil
                    return dispatchKey(vkey: vk, ch: nil, mods: 0, pressed: false, client: client)
                } else {
                    shiftTapArmed = nil
                }
            } else {
                shiftTapArmed = nil
            }
            return false
        }

        guard event.type == .keyDown else { return false }
        shiftTapArmed = nil

        let mods = encodeModifiers(event.modifierFlags)
        let vkey = mapMacKeyCodeToVk(event.keyCode, chars: event.charactersIgnoringModifiers)
        let ch = event.characters?.first
        return dispatchKey(vkey: vkey, ch: ch, mods: mods, pressed: true, client: client)
    }

    private func dispatchKey(vkey: UInt16, ch: Character?, mods: UInt8, pressed: Bool, client: IMKTextInput) -> Bool {
        var lineRect = NSRect.zero
        _ = client.attributes(forCharacterIndex: 0, lineHeightRectangle: &lineRect)
        let cx = Int(lineRect.origin.x)
        let cy = Int(lineRect.origin.y)
        let cw = max(1, Int(lineRect.size.width))
        let chH = max(18, Int(lineRect.size.height))
        let cp = ch?.unicodeScalars.first?.value ?? 0

        let cmd = "KEY\t\(vkey)\t\(cp)\t\(mods)\t\(pressed ? 1 : 0)\t\(cx),\(cy),\(cw),\(chH)\n"
        guard let resp = ipc.sendLine(cmd) else { return false }
        let parts = resp.trimmingCharacters(in: .newlines).split(separator: "\t", omittingEmptySubsequences: false)
        guard parts.count >= 5, parts[0] == "KEYRES" else { return false }

        let handled = parts[1] == "1"
        let preedit = wireUnesc(String(parts[2]))
        let hasCommit = parts[3] == "1"
        let commitText = wireUnesc(String(parts[4]))

        if hasCommit {
            client.insertText(commitText, replacementRange: NSRange(location: NSNotFound, length: NSNotFound))
        }
        if !preedit.isEmpty {
            let attr = NSAttributedString(
                string: preedit,
                attributes: [.underlineStyle: NSUnderlineStyle.single.rawValue]
            )
            client.setMarkedText(
                attr,
                selectionRange: NSRange(location: preedit.utf16.count, length: 0),
                replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
            )
            if let popupLine = ipc.sendLine("GETPOPUP\n") {
                Self.panel.updateFromWireLine(popupLine, anchorRect: lineRect)
            }
        } else {
            client.setMarkedText(
                "",
                selectionRange: NSRange(location: 0, length: 0),
                replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
            )
            Self.panel.hidePanel()
        }
        return handled
    }

    private func encodeModifiers(_ flags: NSEvent.ModifierFlags) -> UInt8 {
        var m: UInt8 = 0
        if flags.contains(.control) { m |= 1 }
        if flags.contains(.shift) { m |= 2 }
        if flags.contains(.option) { m |= 4 }
        if flags.contains(.command) { m |= 8 }
        return m
    }

    private func mapMacKeyCodeToVk(_ keyCode: UInt16, chars: String?) -> UInt16 {
        switch keyCode {
        case 51: return 0x08 // Backspace
        case 48: return 0x09 // Tab
        case 36, 76: return 0x0D // Enter
        case 53: return 0x1B // Escape
        case 49: return 0x20 // Space
        case 116: return 0x21 // PageUp
        case 121: return 0x22 // PageDown
        case 123: return 0x25 // Left
        case 126: return 0x26 // Up
        case 124: return 0x27 // Right
        case 125: return 0x28 // Down
        case 117: return 0x2E // Forward Delete
        case 43: return 0xBC // Comma
        case 47: return 0xBE // Period
        case 27: return 0xBD // Minus
        case 24: return 0xBB // Equal
        default:
            if let scalar = chars?.uppercased().unicodeScalars.first, scalar.isASCII {
                return UInt16(scalar.value)
            }
            return 0
        }
    }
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

@main
enum AzPinyinApp {
    static func main() {
        let bundleId = Bundle.main.bundleIdentifier ?? "dev.azpinyin.inputmethod.AzPinyin"
        let server = IMKServer(name: "AzPinyin_Connection", bundleIdentifier: bundleId)
        _ = server
        NSApplication.shared.run()
    }
}
